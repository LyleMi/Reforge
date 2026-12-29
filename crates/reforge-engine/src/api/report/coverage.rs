use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use reforge_schema::{
    AnalysisCoverage, CoverageLimitation, CoverageStatus, LanguageCoverage, RuleExecution,
    SuppressionSummary,
};

use crate::api::config::{Analysis, Config, owner_selected};
use crate::model::{Rule, RunResult};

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
    for spec in crate::manifest::rule_registry()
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
                && crate::manifest::analysis_name(kind) == analysis.as_str()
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

fn unified_rule(kind: Rule) -> String {
    kind.rule_id().to_owned()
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
}

fn parse_failure(count: usize) -> CoverageLimitation {
    CoverageLimitation {
        code: "parse_failure".into(),
        count,
        message: "source files could not be parsed".into(),
    }
}

fn codebase_ast_supports(_language: &str) -> bool {
    true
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

pub(super) fn unused_config_suppressions(run: &RunResult, config: &Config) -> Vec<String> {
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
            let spec = crate::manifest::rule_spec(kind);
            config.rule_enabled(&spec.rule, spec.default_enabled)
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
                ],
            },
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
