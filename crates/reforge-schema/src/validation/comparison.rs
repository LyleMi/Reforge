use std::collections::{BTreeMap, BTreeSet};

use crate::{
    AnalysisCoverage, AnalysisProvenance, BaselineEntry, BaselineState, CoverageLimitation,
    CoverageStatus, Issue, IssueKind, LanguageCoverage, Report, RuleActivation, RuleExecution,
};

pub(crate) fn coverage_is_downgraded(
    current: &AnalysisCoverage,
    previous: &AnalysisCoverage,
) -> bool {
    status_downgraded(current.status, previous.status)
        || limitations_increased(&current.limitations, &previous.limitations)
        || previous.languages.iter().any(|(language, before)| {
            match current.languages.get(language) {
                Some(after) => language_is_downgraded(after, before),
                None => language_reporting_dropped(current),
            }
        })
        || current.languages.iter().any(|(language, after)| {
            !previous.languages.contains_key(language) && language_is_degraded(after)
        })
        || previous.rules.iter().any(|(rule, before)| {
            if before.enabled_source == RuleActivation::Disabled {
                current
                    .rules
                    .get(rule)
                    .is_some_and(rule_is_active_and_degraded)
            } else {
                current.rules.get(rule).is_none_or(|after| {
                    after.enabled_source == RuleActivation::Disabled
                        || status_downgraded(after.status, before.status)
                        || limitations_increased(&after.limitations, &before.limitations)
                })
            }
        })
        || current.rules.iter().any(|(rule, after)| {
            !previous.rules.contains_key(rule) && rule_is_active_and_degraded(after)
        })
}

fn status_downgraded(current: CoverageStatus, previous: CoverageStatus) -> bool {
    current.rank() < previous.rank()
        || (previous == CoverageStatus::NotApplicable && is_degraded_status(current))
}

fn language_reporting_dropped(current: &AnalysisCoverage) -> bool {
    current.scanned_files > 0 && current.languages.is_empty()
}

fn language_is_downgraded(current: &LanguageCoverage, previous: &LanguageCoverage) -> bool {
    status_downgraded(current.status, previous.status)
        || limitations_increased(&current.limitations, &previous.limitations)
        || previous.capabilities.iter().any(|(capability, before)| {
            current.capabilities.get(capability).is_none_or(|after| {
                status_downgraded(after.status, before.status)
                    || limitations_increased(&after.limitations, &before.limitations)
            })
        })
        || current.capabilities.iter().any(|(capability, after)| {
            !previous.capabilities.contains_key(capability)
                && receipt_is_degraded(after.status, &after.limitations)
        })
}

fn is_degraded_status(status: CoverageStatus) -> bool {
    matches!(
        status,
        CoverageStatus::Partial | CoverageStatus::Unsupported
    )
}

fn receipt_is_degraded(status: CoverageStatus, limitations: &[CoverageLimitation]) -> bool {
    is_degraded_status(status) || !limitations.is_empty()
}

fn rule_is_active_and_degraded(rule: &RuleExecution) -> bool {
    rule.enabled_source != RuleActivation::Disabled
        && receipt_is_degraded(rule.status, &rule.limitations)
}

fn language_is_degraded(language: &LanguageCoverage) -> bool {
    receipt_is_degraded(language.status, &language.limitations)
        || language
            .capabilities
            .values()
            .any(|cap| receipt_is_degraded(cap.status, &cap.limitations))
}

fn has_degraded_child(coverage: &AnalysisCoverage) -> bool {
    coverage.languages.values().any(|lang| {
        is_degraded_status(lang.status)
            || lang
                .capabilities
                .values()
                .any(|cap| is_degraded_status(cap.status))
    }) || coverage.rules.values().any(|rule| {
        rule.enabled_source != RuleActivation::Disabled && is_degraded_status(rule.status)
    })
}

fn limitation_counts(limitations: &[CoverageLimitation]) -> BTreeMap<&str, usize> {
    let mut counts = BTreeMap::new();
    for limitation in limitations {
        let entry = counts.entry(limitation.code.as_str()).or_insert(0usize);
        *entry = entry.saturating_add(limitation.count);
    }
    counts
}

fn limitations_increased(current: &[CoverageLimitation], previous: &[CoverageLimitation]) -> bool {
    let prev_counts = limitation_counts(previous);
    limitation_counts(current).into_iter().any(|(code, count)| {
        let prev = prev_counts.get(code).copied().unwrap_or(0);
        if code == "unsupported_language" {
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

pub(crate) fn baseline_comparability_unknowns(
    current: &Report,
    baseline: &Report,
) -> Vec<(String, String)> {
    let mut unknowns = BTreeSet::<(String, String)>::new();
    if current.provenance.scope_digest != baseline.provenance.scope_digest {
        unknowns.insert(("provenance:scope".into(), "scope_changed".into()));
    }
    let analyses: BTreeSet<&str> = current
        .provenance
        .analyses
        .keys()
        .chain(baseline.provenance.analyses.keys())
        .chain(current.coverage.keys())
        .chain(baseline.coverage.keys())
        .map(String::as_str)
        .collect();
    for analysis in analyses {
        let (Some(now_prov), Some(prev_prov)) = (
            current.provenance.analyses.get(analysis),
            baseline.provenance.analyses.get(analysis),
        ) else {
            unknowns.insert((
                format!("provenance:{analysis}"),
                "analysis_not_evaluated".into(),
            ));
            continue;
        };
        match (
            current.coverage.get(analysis),
            baseline.coverage.get(analysis),
        ) {
            (None, None) => check_analysis_digests(&mut unknowns, analysis, now_prov, prev_prov),
            (Some(now_cov), Some(prev_cov)) => {
                let active_rules: BTreeSet<&str> = now_cov
                    .rules
                    .iter()
                    .chain(prev_cov.rules.iter())
                    .filter(|(_, exec)| exec.enabled_source != RuleActivation::Disabled)
                    .map(|(rule, _)| rule.as_str())
                    .collect();
                if active_rules.is_empty() {
                    check_analysis_digests(&mut unknowns, analysis, now_prov, prev_prov);
                }
                for rule in active_rules {
                    let reason = rule_provenance_unknown(current, baseline, rule).or_else(|| {
                        let ok = matches!(
                            (now_cov.rules.get(rule), prev_cov.rules.get(rule)),
                            (Some(now), Some(before)) if comparable_rule_coverage(now, before)
                        );
                        (!ok).then(|| "coverage_changed".to_string())
                    });
                    if let Some(reason) = reason {
                        unknowns.insert((format!("provenance:{rule}"), reason));
                    }
                }
                if !comparable_analysis_coverage(now_cov, prev_cov)
                    || coverage_is_downgraded(now_cov, prev_cov)
                {
                    unknowns.insert((format!("coverage:{analysis}"), "coverage_changed".into()));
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

pub(crate) fn comparison_entry(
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
        && relevant_rules.iter().all(|rule| {
            matches!(
                (now_cov.rules.get(*rule), base_cov.rules.get(*rule)),
                (Some(now), Some(before)) if comparable_rule_coverage(now, before)
            )
        });
    (!comparable).then(|| "coverage_changed".into())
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

fn comparable_receipt(
    current: (CoverageStatus, &[CoverageLimitation]),
    baseline: (CoverageStatus, &[CoverageLimitation]),
    partial_explained: Option<bool>,
    allow_unsupported: Option<fn(&str) -> bool>,
) -> bool {
    if current.0 != baseline.0 {
        return false;
    }
    let both_empty = current.1.is_empty() && baseline.1.is_empty();
    match current.0 {
        CoverageStatus::Observed => both_empty,
        CoverageStatus::NotApplicable => {
            both_empty
                || comparable_limitations(current.1, baseline.1, |c| c == "policy_not_configured")
        }
        CoverageStatus::Partial => match partial_explained {
            None => comparable_limitations(current.1, baseline.1, |c| c == "unsupported_language"),
            Some(explained) => {
                // Rules parsing a failing language record `parse_failure` on their own receipt and
                // are rejected above; an unchanged failure in an unrelated language does not block
                // comparison for unaffected rules.
                (both_empty && explained)
                    || comparable_limitations(current.1, baseline.1, |c| {
                        matches!(c, "unsupported_language" | "parse_failure")
                    })
            }
        },
        CoverageStatus::Unsupported => allow_unsupported.is_some_and(|allow| {
            both_empty || comparable_limitations(current.1, baseline.1, allow)
        }),
    }
}

fn comparable_language_coverage(current: &LanguageCoverage, baseline: &LanguageCoverage) -> bool {
    let caps_ok = current.capabilities.len() == baseline.capabilities.len()
        && current.capabilities.iter().all(|(cap, now)| {
            baseline.capabilities.get(cap).is_some_and(|before| {
                comparable_receipt(
                    (now.status, &now.limitations),
                    (before.status, &before.limitations),
                    None,
                    Some(|c| c.starts_with("unsupported_") || c.ends_with("_unsupported")),
                )
            })
        });
    if !caps_ok {
        return false;
    }
    let has_degraded_cap = current
        .capabilities
        .values()
        .any(|cap| is_degraded_status(cap.status));
    comparable_receipt(
        (current.status, &current.limitations),
        (baseline.status, &baseline.limitations),
        Some(has_degraded_cap),
        Some(|c| c == "unsupported_language"),
    )
}

fn comparable_analysis_coverage(current: &AnalysisCoverage, baseline: &AnalysisCoverage) -> bool {
    if !comparable_receipt(
        (current.status, &current.limitations),
        (baseline.status, &baseline.limitations),
        Some(has_degraded_child(current) && has_degraded_child(baseline)),
        None,
    ) {
        return false;
    }
    baseline
        .languages
        .iter()
        .all(|(lang, before)| match current.languages.get(lang) {
            Some(now) => comparable_language_coverage(now, before),
            None => !language_reporting_dropped(current) && !language_is_degraded(before),
        })
        && current
            .languages
            .iter()
            .all(|(lang, now)| baseline.languages.contains_key(lang) || !language_is_degraded(now))
}

fn comparable_rule_coverage(current: &RuleExecution, baseline: &RuleExecution) -> bool {
    current.enabled_source == baseline.enabled_source
        && current.maturity == baseline.maturity
        && comparable_receipt(
            (current.status, &current.limitations),
            (baseline.status, &baseline.limitations),
            None,
            None,
        )
}
