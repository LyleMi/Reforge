use std::collections::BTreeMap;
use std::path::Path;

use reforge_schema::{
    AnalysisCoverage, CoverageLimitation, CoverageStatus, LanguageCoverage, SuppressionSummary,
};

use crate::config::{Analysis, Config};
use crate::lang::language_name_for_path;
use crate::model::{RunResult, parse_failure_limitation, source_read_failure_limitation};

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
                configured_analysis_coverage(run, *analysis),
            )
        })
        .collect()
}

fn configured_analysis_coverage(run: &RunResult, analysis: Analysis) -> AnalysisCoverage {
    let limitations = match analysis {
        Analysis::Codebase => codebase_limitations(run),
    };
    let rules = run
        .rule_execution
        .iter()
        .filter(|(kind, _)| crate::manifest::analysis_name(**kind) == analysis.as_str())
        .map(|(kind, exec)| (kind.rule_id().to_owned(), exec.clone()))
        .collect();
    let mut coverage = AnalysisCoverage {
        status: CoverageStatus::Observed,
        scanned_files: run.stats.source_files_analyzed,
        languages: language_coverage(run),
        rules,
        limitations,
    };
    if !coverage.limitations.is_empty() || coverage.has_degraded_child_status() {
        coverage.status = CoverageStatus::Partial;
    }
    coverage
}

fn language_coverage(run: &RunResult) -> BTreeMap<String, LanguageCoverage> {
    let mut languages = BTreeMap::<String, LanguageCoverage>::new();
    let mut parse_failure_counts = BTreeMap::<&str, usize>::new();
    let mut source_failure_counts = BTreeMap::<&str, usize>::new();

    for file in &run.raw_metrics.files {
        if let Some(lang) = language_name_for_path(Path::new(&file.path)) {
            languages.entry(lang.into()).or_default().files += 1;
        }
    }
    for failure in &run.source_failures {
        if let Some(lang) = language_name_for_path(Path::new(&failure.path)) {
            languages.entry(lang.into()).or_default();
            *source_failure_counts.entry(lang).or_insert(0) += 1;
        }
    }
    for failure in &run.parse_failures {
        if !failure.language.trim().is_empty() {
            languages.entry(failure.language.clone()).or_default();
            *parse_failure_counts
                .entry(failure.language.as_str())
                .or_insert(0) += 1;
        }
    }
    for function in &run.raw_metrics.functions {
        if let Some(lang) = language_name_for_path(Path::new(&function.path)) {
            languages.entry(lang.into()).or_default().functions += 1;
        }
    }
    for (language, coverage) in &mut languages {
        if let Some(&count) = parse_failure_counts.get(language.as_str()) {
            coverage.status = CoverageStatus::Partial;
            coverage.limitations.push(parse_failure_limitation(count));
        }
        if let Some(&count) = source_failure_counts.get(language.as_str()) {
            coverage.status = CoverageStatus::Partial;
            coverage
                .limitations
                .push(source_read_failure_limitation(count));
        }
    }
    languages
}

fn codebase_limitations(run: &RunResult) -> Vec<CoverageLimitation> {
    let mut limitations = Vec::new();
    if !run.source_failures.is_empty() {
        limitations.push(source_read_failure_limitation(run.source_failures.len()));
    }
    if !run.parse_failures.is_empty() {
        limitations.push(parse_failure_limitation(run.parse_failures.len()));
    }
    limitations
}

fn unused_config_suppressions(run: &RunResult, config: &Config) -> Vec<String> {
    let mut unused: Vec<_> = run
        .suppression_summary
        .unused_config_suppressions
        .iter()
        .filter(|e| config.is_rule_selected(e.rule))
        .map(|e| e.label.clone())
        .collect();
    unused.sort();
    unused.dedup();
    unused
}

pub(super) fn suppression_summary(run: &RunResult, config: &Config) -> SuppressionSummary {
    let by_rule: BTreeMap<String, usize> = run
        .suppression_summary
        .suppressed_by_kind
        .iter()
        .filter(|(k, _)| config.is_rule_selected(**k))
        .map(|(k, count)| (k.rule_id().to_owned(), *count))
        .collect();
    SuppressionSummary {
        evidence_count: by_rule.values().sum(),
        by_rule,
        unused_config_suppressions: unused_config_suppressions(run, config),
    }
}

#[cfg(test)]
mod tests {
    use reforge_schema::RuleExecution;

    use super::*;
    use crate::model::{ParseFailure, ParseFailureReason, Rule, UnusedConfigSuppression};

    #[test]
    fn coverage_filters_suppressions_seeds_failed_languages_and_propagates_partial_rules() {
        let mut run = RunResult::default();
        run.suppression_summary.suppressed_by_kind =
            BTreeMap::from([(Rule::LargeFile, 2), (Rule::LongFunction, 3)]);
        run.suppression_summary.unused_config_suppressions = vec![
            UnusedConfigSuppression {
                rule: Rule::LargeFile,
                label: "reforge.codebase.large_file @ src/stale.rs".into(),
            },
            UnusedConfigSuppression {
                rule: Rule::LongFunction,
                label: "reforge.codebase.long_function @ src/disabled.rs".into(),
            },
        ];
        run.parse_failures.push(ParseFailure {
            path: "src/broken.py".into(),
            language: "python".into(),
            reason: ParseFailureReason::SyntaxError,
        });
        run.rule_execution.insert(
            Rule::DependencyCycle,
            RuleExecution {
                status: CoverageStatus::Partial,
                maturity: reforge_schema::RuleMaturity::Stable,
                enabled_source: reforge_schema::RuleActivation::Internal,
                observations: Vec::new(),
                limitations: vec![CoverageLimitation {
                    code: "unresolved_dependency_edge".into(),
                    count: 1,
                    message: "unresolved".into(),
                }],
            },
        );

        let lf_cfg = Config::parse_toml(
            "version = 2\n[rules]\nenable = [\"reforge.codebase.large_file\"]\n",
        )
        .unwrap();
        let summary = suppression_summary(&run, &lf_cfg);
        assert_eq!(summary.evidence_count, 2);
        assert_eq!(
            summary.unused_config_suppressions,
            vec!["reforge.codebase.large_file @ src/stale.rs"]
        );

        let py = &language_coverage(&run)["python"];
        assert_eq!(
            (py.status, py.files, py.limitations[0].code.as_str()),
            (CoverageStatus::Partial, 0, "parse_failure")
        );

        run.parse_failures.clear();
        run.rule_execution
            .get_mut(&Rule::DependencyCycle)
            .unwrap()
            .enabled_source = reforge_schema::RuleActivation::Enable;
        assert_eq!(
            configured_analysis_coverage(&run, Analysis::Codebase).status,
            CoverageStatus::Partial
        );
        run.rule_execution
            .get_mut(&Rule::DependencyCycle)
            .unwrap()
            .enabled_source = reforge_schema::RuleActivation::Disabled;
        assert_eq!(
            configured_analysis_coverage(&run, Analysis::Codebase).status,
            CoverageStatus::Observed
        );

        let mut explicit = Config::defaults();
        explicit
            .select_explicit_rules(&["reforge.codebase.long_function".into()])
            .unwrap();
        assert_eq!(
            explicit.rules.activation(Rule::LargeFile, true),
            reforge_schema::RuleActivation::Disabled
        );
        assert_eq!(
            Config::defaults().rules.activation(Rule::LargeFile, true),
            reforge_schema::RuleActivation::Default
        );
    }
}
