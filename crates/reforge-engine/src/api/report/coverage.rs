use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use reforge_schema::{
    AnalysisCoverage, CoverageLimitation, CoverageStatus, LanguageCoverage, SuppressionSummary,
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
    let mut coverage =
        analysis_coverage_entry(run, &config.enabled, analysis, language_coverage(run));
    for spec in crate::manifest::rule_registry()
        .iter()
        .filter(|spec| spec.analysis == analysis.as_str())
    {
        if let Some(execution) = coverage.rules.get_mut(&spec.rule) {
            execution.maturity = spec.maturity;
            execution.enabled_source = rule_activation(spec, config);
        }
    }
    let is_degraded = |s| matches!(s, CoverageStatus::Partial | CoverageStatus::Unsupported);
    let degraded_lang = coverage
        .languages
        .values()
        .any(|l| is_degraded(l.status) || l.capabilities.values().any(|c| is_degraded(c.status)));
    let degraded_rule = coverage.rules.values().any(|r| {
        r.enabled_source != reforge_schema::RuleActivation::Disabled && is_degraded(r.status)
    });
    if !coverage.limitations.is_empty() || degraded_lang || degraded_rule {
        coverage.status = CoverageStatus::Partial;
    }
    coverage
}

fn rule_activation(
    spec: &crate::model::RuleSpec,
    config: &Config,
) -> reforge_schema::RuleActivation {
    if config.rule_enforced(&spec.rule) {
        reforge_schema::RuleActivation::Enforce
    } else if config.rules.disabled.contains(&spec.rule) {
        reforge_schema::RuleActivation::Disabled
    } else if config.rules.enabled.contains(&spec.rule) {
        reforge_schema::RuleActivation::Enable
    } else if config.rule_enabled(&spec.rule, spec.default_enabled) {
        reforge_schema::RuleActivation::Default
    } else {
        reforge_schema::RuleActivation::Disabled
    }
}

fn analysis_coverage_entry(
    run: &RunResult,
    analyses: &BTreeSet<Analysis>,
    analysis: Analysis,
    languages: BTreeMap<String, LanguageCoverage>,
) -> AnalysisCoverage {
    let limitations = match analysis {
        Analysis::Codebase => codebase_limitations(run),
    };
    let status = if limitations.is_empty() {
        CoverageStatus::Observed
    } else {
        CoverageStatus::Partial
    };
    let rules = run
        .rule_execution
        .iter()
        .filter(|(kind, _)| {
            owner_selected(analyses, **kind)
                && crate::manifest::analysis_name(**kind) == analysis.as_str()
        })
        .map(|(kind, exec)| (kind.rule_id().to_owned(), exec.clone()))
        .collect();
    AnalysisCoverage {
        status,
        scanned_files: run.stats.source_files_analyzed,
        languages,
        rules,
        limitations,
    }
}

fn language_coverage(run: &RunResult) -> BTreeMap<String, LanguageCoverage> {
    let mut languages = BTreeMap::<String, LanguageCoverage>::new();
    for file in &run.raw_metrics.files {
        if let Some(lang) = language_for_path(&file.path) {
            languages.entry(lang.into()).or_default().files += 1;
        }
    }
    for failure in &run.source_failures {
        if let Some(lang) = language_for_path(&failure.path) {
            languages.entry(lang.into()).or_default();
        }
    }
    for failure in &run.parse_failures {
        if !failure.language.trim().is_empty() {
            languages.entry(failure.language.clone()).or_default();
        }
    }
    for function in &run.raw_metrics.functions {
        if let Some(lang) = language_for_path(&function.path) {
            languages.entry(lang.into()).or_default().functions += 1;
        }
    }
    for (language, coverage) in &mut languages {
        let parse_failures = run
            .parse_failures
            .iter()
            .filter(|f| f.language == *language)
            .count();
        if parse_failures > 0 {
            coverage.status = CoverageStatus::Partial;
            coverage.limitations.push(parse_failure(parse_failures));
        }
        let source_lims = crate::model::source_failure_limitations(
            run.source_failures
                .iter()
                .filter(|f| language_for_path(&f.path) == Some(language.as_str())),
        );
        if !source_lims.is_empty() {
            coverage.status = CoverageStatus::Partial;
            coverage.limitations.extend(source_lims);
        }
    }
    languages
}

fn parse_failure(count: usize) -> CoverageLimitation {
    CoverageLimitation {
        code: "parse_failure".into(),
        count,
        message: "source files could not be parsed".into(),
    }
}

pub(super) fn language_for_path(path: &str) -> Option<&'static str> {
    crate::lang::language_name_for_path(Path::new(path))
}

fn codebase_limitations(run: &RunResult) -> Vec<CoverageLimitation> {
    let mut limitations = crate::model::source_failure_limitations(run.source_failures.iter());
    if !run.parse_failures.is_empty() {
        limitations.push(parse_failure(run.parse_failures.len()));
    }
    limitations
}

fn rule_selected(config: &Config, kind: Rule) -> bool {
    owner_selected(&config.enabled, kind) && {
        let spec = crate::manifest::rule_spec(kind);
        config.rule_enabled(&spec.rule, spec.default_enabled)
    }
}

pub(super) fn unused_config_suppressions(run: &RunResult, config: &Config) -> Vec<String> {
    let mut unused: Vec<_> = run
        .suppression_summary
        .unused_config_suppressions
        .iter()
        .filter(|e| e.rule.is_none_or(|k| rule_selected(config, k)))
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
        .filter(|(k, _)| rule_selected(config, **k))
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
    use crate::model::{ParseFailure, ParseFailureReason, UnusedConfigSuppression};

    fn empty_run() -> RunResult {
        RunResult {
            ignore_policy_digest: String::new(),
            source_revision: None,
            summary: crate::model::RunSummary {
                scanned_files: 0,
                detected_evidence_count: 0,
                duration_ms: 0,
            },
            stats: Default::default(),
            raw_metrics: Default::default(),
            suppression_summary: Default::default(),
            parse_failures: Vec::new(),
            source_failures: Vec::new(),
            rule_execution: BTreeMap::new(),
            detected_evidence: Vec::new(),
        }
    }

    #[test]
    fn coverage_filters_suppressions_seeds_failed_languages_and_propagates_partial_rules() {
        let mut run = empty_run();
        run.suppression_summary.suppressed_by_kind =
            BTreeMap::from([(Rule::LargeFile, 2), (Rule::LongFunction, 3)]);
        run.suppression_summary.unused_config_suppressions = vec![
            UnusedConfigSuppression {
                rule: Some(Rule::LargeFile),
                label: "reforge.codebase.large_file @ src/stale.rs".into(),
            },
            UnusedConfigSuppression {
                rule: Some(Rule::LongFunction),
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
        let dep_en = Config::parse_toml(
            "version = 2\n[rules]\nenable = [\"reforge.codebase.dependency_cycle\"]\n",
        )
        .unwrap();
        let dep_dis = Config::parse_toml(
            "version = 2\n[rules]\ndisable = [\"reforge.codebase.dependency_cycle\"]\n",
        )
        .unwrap();
        assert_eq!(
            configured_analysis_coverage(&run, &dep_en, Analysis::Codebase).status,
            CoverageStatus::Partial
        );
        assert_eq!(
            configured_analysis_coverage(&run, &dep_dis, Analysis::Codebase).status,
            CoverageStatus::Observed
        );

        let mut explicit = Config::defaults();
        explicit
            .select_explicit_rules(&["reforge.codebase.long_function".into()])
            .unwrap();
        let mut spec = crate::manifest::rule_spec(Rule::LargeFile).clone();
        spec.default_enabled = true;
        assert_eq!(
            rule_activation(&spec, &explicit),
            reforge_schema::RuleActivation::Disabled
        );
        assert_eq!(
            rule_activation(&spec, &Config::defaults()),
            reforge_schema::RuleActivation::Default
        );
    }
}
