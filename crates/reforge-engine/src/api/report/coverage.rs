use super::*;

pub(super) fn analysis_coverage(
    run: &RunResult,
    config: &Config,
) -> BTreeMap<String, AnalysisCoverage> {
    config
        .enabled
        .iter()
        .map(|analysis| {
            (
                analysis.as_str().into(),
                configured_analysis_coverage(run, config, *analysis),
            )
        })
        .collect()
}

fn configured_analysis_coverage(
    run: &RunResult,
    config: &Config,
    analysis: Analysis,
) -> AnalysisCoverage {
    let mut coverage = analysis_coverage_entry(
        run,
        &config.enabled,
        analysis,
        language_coverage(run, analysis),
    );
    for spec in crate::detectors::manifest::rule_registry()
        .iter()
        .filter(|spec| spec.analysis == analysis.as_str())
    {
        if let Some(execution) = coverage.rules.get_mut(&spec.rule) {
            execution.maturity = spec.maturity.to_schema();
            execution.enabled_source = rule_activation(spec, config);
        }
    }
    coverage
}

fn rule_activation(
    spec: &crate::model::RuleSpec,
    config: &Config,
) -> reforge_schema::RuleActivation {
    if config.rule_enforced(&spec.rule) {
        return reforge_schema::RuleActivation::Enforce;
    }
    if config.rules.disabled.contains(&spec.rule) {
        return reforge_schema::RuleActivation::Disabled;
    }
    if config.rules.enabled.contains(&spec.rule) {
        return reforge_schema::RuleActivation::Enable;
    }
    if spec.default_enabled {
        return reforge_schema::RuleActivation::Default;
    }
    if spec.maturity == crate::model::RuleMaturity::Experimental {
        return reforge_schema::RuleActivation::Internal;
    }
    reforge_schema::RuleActivation::Disabled
}

fn analysis_coverage_entry(
    run: &RunResult,
    analyses: &BTreeSet<Analysis>,
    analysis: Analysis,
    languages: BTreeMap<String, LanguageCoverage>,
) -> AnalysisCoverage {
    let limitations = match analysis {
        Analysis::Codebase => codebase_limitations(run, &languages),
        Analysis::Dataflow => dataflow_limitations(run, &languages),
    };
    let status = if limitations.is_empty() {
        CoverageStatus::Observed
    } else {
        CoverageStatus::Partial
    };
    AnalysisCoverage {
        status,
        scanned_files: run.stats.source_files_analyzed,
        languages,
        rules: rule_execution(run, |kind| {
            owner_selected(analyses, kind)
                && crate::detectors::manifest::analysis_name(kind) == analysis.as_str()
        }),
        limitations,
    }
}

fn rule_execution(
    run: &RunResult,
    selected: impl Fn(Rule) -> bool,
) -> BTreeMap<String, RuleExecution> {
    run.rule_execution
        .iter()
        .filter(|(kind, _)| selected(**kind))
        .map(|(kind, execution)| (unified_rule(*kind), execution.clone()))
        .collect()
}

fn language_coverage(run: &RunResult, analysis: Analysis) -> BTreeMap<String, LanguageCoverage> {
    let mut languages = BTreeMap::<String, LanguageCoverage>::new();
    for file in &run.raw_metrics.files {
        if let Some(language) = language_for_path(&file.path) {
            languages.entry(language.into()).or_default().files += 1;
        }
    }
    for failure in &run.source_failures {
        if let Some(language) = language_for_path(&failure.path) {
            languages.entry(language.into()).or_default();
        }
    }
    for function in &run.raw_metrics.functions {
        if let Some(language) = language_for_path(&function.path) {
            languages.entry(language.into()).or_default().functions += 1;
        }
    }
    for (language, coverage) in &mut languages {
        apply_language_status(run, analysis, language, coverage);
    }
    languages
}

fn apply_language_status(
    run: &RunResult,
    analysis: Analysis,
    language: &str,
    coverage: &mut LanguageCoverage,
) {
    if analysis == Analysis::Dataflow && !dataflow_supports(language) {
        coverage.functions = 0;
        coverage.status = CoverageStatus::Unsupported;
        coverage.limitations.push(CoverageLimitation {
            code: "unsupported_language".into(),
            count: coverage.files.max(1),
            message: format!("{language} is not supported by Dataflow analysis"),
        });
        return;
    }
    if analysis == Analysis::Codebase && !codebase_ast_supports(language) {
        coverage.status = CoverageStatus::Partial;
        coverage.limitations.push(CoverageLimitation {
            code: "unsupported_language".into(),
            count: coverage.files.max(1),
            message: format!(
                "{language} is not parsed for AST-level Codebase analysis; only file and dependency rules apply"
            ),
        });
    }
    let parse_failures = run
        .parse_failures
        .iter()
        .filter(|failure| failure.language == language)
        .count();
    if parse_failures > 0 {
        coverage.status = CoverageStatus::Partial;
        coverage.limitations.push(parse_failure(parse_failures));
    }
    let source_limitations = crate::model::source_failure_limitations(
        run.source_failures
            .iter()
            .filter(|failure| language_for_path(&failure.path) == Some(language)),
    );
    if !source_limitations.is_empty() {
        coverage.status = CoverageStatus::Partial;
        coverage
            .limitations
            .extend(source_limitations.iter().cloned());
    }
    if analysis == Analysis::Dataflow {
        coverage.capabilities = dataflow_capability_receipts(run, language, parse_failures);
        apply_source_capability_limitations(coverage, &source_limitations);
        // Dataflow per-language coverage must report Partial (not Observed) when
        // any capability (e.g. direct_calls, field_flow, dynamic_dispatch) is Partial
        // or Unsupported.
        if coverage
            .capabilities
            .values()
            .any(|receipt| receipt.status != CoverageStatus::Observed)
        {
            coverage.status = CoverageStatus::Partial;
        }
    }
}

fn apply_source_capability_limitations(
    coverage: &mut LanguageCoverage,
    limitations: &[CoverageLimitation],
) {
    if limitations.is_empty() {
        return;
    }
    for receipt in coverage.capabilities.values_mut() {
        if receipt.status != CoverageStatus::Unsupported {
            receipt.status = CoverageStatus::Partial;
            receipt.limitations.extend_from_slice(limitations);
        }
    }
}

#[derive(Clone, Copy)]
enum CapabilityMode {
    Syntax,
    DirectCalls,
    Unsupported {
        code: &'static str,
        message: &'static str,
    },
}

struct CapabilitySpec {
    name: &'static str,
    mode: CapabilityMode,
}

const DATAFLOW_CAPABILITIES: &[CapabilitySpec] = &[
    CapabilitySpec {
        name: "syntax",
        mode: CapabilityMode::Syntax,
    },
    CapabilitySpec {
        name: "symbols",
        mode: CapabilityMode::Syntax,
    },
    CapabilitySpec {
        name: "lexical_scopes",
        mode: CapabilityMode::Syntax,
    },
    CapabilitySpec {
        name: "local_def_use",
        mode: CapabilityMode::Syntax,
    },
    CapabilitySpec {
        name: "direct_calls",
        mode: CapabilityMode::DirectCalls,
    },
    CapabilitySpec {
        name: "call_return_composition",
        mode: CapabilityMode::DirectCalls,
    },
    CapabilitySpec {
        name: "field_flow",
        mode: CapabilityMode::Unsupported {
            code: "field_flow_unsupported",
            message: "field and heap alias flow is modeled for observation but not exact",
        },
    },
    CapabilitySpec {
        name: "dynamic_dispatch",
        mode: CapabilityMode::Unsupported {
            code: "dynamic_dispatch_unsupported",
            message: "method, trait, interface, member, and dynamic dispatch are not resolved",
        },
    },
];

fn dataflow_capability_receipts(
    run: &RunResult,
    language: &str,
    parse_failures: usize,
) -> BTreeMap<String, reforge_schema::CapabilityReceipt> {
    let syntax_status = status_for_limitations(parse_failures);
    let unresolved_count = run
        .flow_analysis
        .unresolved_edges_by_language
        .get(language)
        .copied()
        .unwrap_or_default();
    let direct_status = status_for_limitations(parse_failures + unresolved_count);

    DATAFLOW_CAPABILITIES
        .iter()
        .map(|spec| {
            let mut receipt = match spec.mode {
                CapabilityMode::Syntax => receipt(syntax_status),
                CapabilityMode::DirectCalls => {
                    let mut receipt = receipt(direct_status);
                    if unresolved_count > 0 {
                        // Use unified `unresolved_flow_edge` code matching top-level and rule
                        // limitations so `unresolved_limitation_counts()` never double-counts.
                        receipt.limitations.push(CoverageLimitation {
                            code: "unresolved_flow_edge".into(),
                            count: unresolved_count,
                            message: "ambiguous or unsupported calls were not connected".into(),
                        });
                    }
                    receipt
                }
                CapabilityMode::Unsupported { code, message } => {
                    reforge_schema::CapabilityReceipt {
                        status: CoverageStatus::Unsupported,
                        limitations: vec![CoverageLimitation {
                            code: code.into(),
                            count: 1,
                            message: message.into(),
                        }],
                    }
                }
            };
            if parse_failures > 0 && receipt.status.is_observable() {
                receipt.limitations.push(parse_failure(parse_failures));
            }
            (spec.name.into(), receipt)
        })
        .collect()
}

fn status_for_limitations(count: usize) -> CoverageStatus {
    if count == 0 {
        CoverageStatus::Observed
    } else {
        CoverageStatus::Partial
    }
}

fn receipt(status: CoverageStatus) -> reforge_schema::CapabilityReceipt {
    reforge_schema::CapabilityReceipt {
        status,
        limitations: Vec::new(),
    }
}

fn parse_failure(count: usize) -> CoverageLimitation {
    CoverageLimitation {
        code: "parse_failure".into(),
        count,
        message: "source files could not be parsed".into(),
    }
}

fn codebase_ast_supports(language: &str) -> bool {
    !matches!(language, "c" | "cpp")
}

fn dataflow_supports(language: &str) -> bool {
    matches!(
        language,
        "rust" | "javascript" | "typescript" | "tsx" | "python"
    )
}

pub(super) fn language_for_path(path: &str) -> Option<&'static str> {
    crate::lang::language_name_for_path(Path::new(path))
}

fn structure_limitations(
    run: &RunResult,
    parse_language_supported: impl Fn(&str) -> bool,
) -> Vec<CoverageLimitation> {
    let mut limitations = Vec::new();
    limitations.extend(crate::model::source_failure_limitations(
        run.source_failures.iter(),
    ));
    let parse_failures = run
        .parse_failures
        .iter()
        .filter(|failure| parse_language_supported(&failure.language))
        .count();
    if parse_failures > 0 {
        limitations.push(parse_failure(parse_failures));
    }
    limitations
}

fn codebase_limitations(
    run: &RunResult,
    languages: &BTreeMap<String, LanguageCoverage>,
) -> Vec<CoverageLimitation> {
    let mut limitations = structure_limitations(run, codebase_ast_supports);
    let mut unsupported_files = 0;
    let mut unsupported_langs = Vec::new();
    for (language, receipt) in languages {
        if !codebase_ast_supports(language) {
            unsupported_files += receipt.files.max(1);
            unsupported_langs.push(language.as_str());
        }
    }
    if unsupported_files > 0 {
        limitations.push(CoverageLimitation {
            code: "unsupported_language".into(),
            count: unsupported_files,
            message: format!(
                "Codebase AST analysis does not support {} source file(s) in: {}",
                unsupported_files,
                unsupported_langs.join(", ")
            ),
        });
    }
    limitations
}

fn dataflow_limitations(
    run: &RunResult,
    languages: &BTreeMap<String, LanguageCoverage>,
) -> Vec<CoverageLimitation> {
    let mut limitations = structure_limitations(run, dataflow_supports);
    let mut unsupported_files = 0;
    let mut unsupported_langs = Vec::new();
    for (language, receipt) in languages {
        if !dataflow_supports(language) {
            unsupported_files += receipt.files.max(1);
            unsupported_langs.push(language.as_str());
        }
    }
    if unsupported_files > 0 {
        limitations.push(CoverageLimitation {
            code: "unsupported_language".into(),
            count: unsupported_files,
            message: format!(
                "Dataflow analysis does not support {} source file(s) in: {}",
                unsupported_files,
                unsupported_langs.join(", ")
            ),
        });
    }
    if run.flow_analysis.unresolved_edges > 0 {
        limitations.push(CoverageLimitation {
            code: "unresolved_flow_edge".into(),
            count: run.flow_analysis.unresolved_edges,
            message: "flow edges could not be resolved exactly".into(),
        });
    }
    if run.flow_analysis.truncated_paths > 0 {
        limitations.push(CoverageLimitation {
            code: "truncated_flow_path".into(),
            count: run.flow_analysis.truncated_paths,
            message: "flow path search reached a configured budget".into(),
        });
    }
    limitations
}

pub(super) fn unused_config_suppressions(run: &RunResult, config: &Config) -> Vec<String> {
    let registry = crate::detectors::manifest::rule_registry();
    let mut unused = run
        .suppression_summary
        .unused_config_suppressions
        .iter()
        .filter(|entry| {
            let Some(kind) = entry.rule else {
                return true;
            };
            if !owner_selected(&config.enabled, kind) {
                return false;
            }
            registry
                .iter()
                .find(|spec| spec.kind == kind)
                .is_some_and(|spec| config.rule_enabled(&spec.rule, spec.default_enabled))
        })
        .map(|entry| entry.label.clone())
        .collect::<Vec<_>>();
    unused.sort();
    unused.dedup();
    unused
}

pub(super) fn suppression_summary(run: &RunResult, config: &Config) -> SuppressionSummary {
    let analyses = &config.enabled;
    SuppressionSummary {
        evidence_count: run
            .suppression_summary
            .suppressed_by_kind
            .iter()
            .filter(|(kind, _)| owner_selected(analyses, **kind))
            .map(|(_, count)| count)
            .sum(),
        by_rule: run
            .suppression_summary
            .suppressed_by_kind
            .iter()
            .filter(|(kind, _)| owner_selected(analyses, **kind))
            .map(|(kind, count)| (unified_rule(*kind), *count))
            .collect(),
        unused_config_suppressions: unused_config_suppressions(run, config),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::UnusedConfigSuppression;

    #[test]
    fn unused_config_suppressions_filters_by_selected_analysis_and_enabled_rules() {
        let run = RunResult {
            ignore_policy_digest: String::new(),
            source_revision: None,
            summary: crate::model::RunSummary {
                scanned_files: 0,
                detected_evidence_count: 0,
                similar_function_group_count: 0,
                duration_ms: 0,
                churn: crate::model::ChurnSummary {
                    mode: crate::execution::ChurnMode::Off,
                    enabled: false,
                    status: "disabled".into(),
                    reason: None,
                    window_days: 0,
                    max_commit_lines: 0,
                },
            },
            stats: crate::model::RunStats::default(),
            raw_metrics: crate::model::RawMetrics::default(),
            suppression_summary: crate::model::SuppressionSummary {
                suppressed_count: 0,
                suppressed_by_kind: BTreeMap::new(),
                unused_config_suppressions: vec![
                    UnusedConfigSuppression {
                        rule: Some(Rule::LargeFile),
                        label: "reforge.codebase.large_file @ src/stale.rs".into(),
                    },
                    UnusedConfigSuppression {
                        rule: Some(Rule::LongFunction),
                        label: "reforge.codebase.long_function @ src/disabled.rs".into(),
                    },
                    UnusedConfigSuppression {
                        rule: Some(Rule::ExcessiveRelay),
                        label: "reforge.dataflow.excessive_relay @ src/df.rs".into(),
                    },
                ],
            },
            flow_analysis: crate::model::FlowAnalysisSummary::default(),
            parse_failures: Vec::new(),
            source_failures: Vec::new(),
            rule_execution: BTreeMap::new(),
            detected_evidence: Vec::new(),
        };

        let config = Config::parse_toml(
            "version = 2\n[analysis]\nenabled = [\"codebase\"]\n[rules]\nenable = [\"reforge.codebase.large_file\"]\n",
        )
        .unwrap();
        assert_eq!(
            unused_config_suppressions(&run, &config),
            vec!["reforge.codebase.large_file @ src/stale.rs"]
        );
    }
}
