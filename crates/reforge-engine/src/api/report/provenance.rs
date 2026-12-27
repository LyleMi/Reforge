use super::*;

pub(super) fn report_provenance(
    run: &RunResult,
    config: &Config,
) -> reforge_schema::ReportProvenance {
    reforge_schema::ReportProvenance {
        identity_scheme: reforge_schema::IDENTITY_SCHEME.into(),
        scope_digest: provenance_digest("scope", &scope_values(run, config)),
        analyses: analysis_provenance(config),
        rules: rule_provenance(config),
    }
}

fn scope_values(run: &RunResult, config: &Config) -> Vec<String> {
    let mut values = vec![
        format!("include_hidden={}", config.scope.include_hidden),
        format!("include_generated={}", config.scope.include_generated),
        format!("no_gitignore={}", config.scope.no_gitignore),
        format!("exclude_tests={}", config.scope.exclude_tests),
        format!("ignore_policy_digest={}", run.ignore_policy_digest),
        format!(
            "suppressions={}",
            config
                .source
                .get("suppressions")
                .map(ToString::to_string)
                .unwrap_or_default()
        ),
    ];
    let mut ignore_paths = config
        .scope
        .ignore_paths
        .iter()
        .map(|path| format!("ignore_path={path}"))
        .collect::<Vec<_>>();
    ignore_paths.sort();
    ignore_paths.dedup();
    values.extend(ignore_paths);
    values.sort();
    values
}

fn analysis_provenance(config: &Config) -> BTreeMap<String, reforge_schema::AnalysisProvenance> {
    config
        .enabled
        .iter()
        .map(|analysis| {
            let analysis_name = analysis.as_str();
            let analysis_value = config
                .source
                .get(analysis_name)
                .map(ToString::to_string)
                .unwrap_or_default();
            let policy_value = match *analysis {
                Analysis::Dataflow => config
                    .source
                    .get(ANALYSIS_DATAFLOW)
                    .and_then(|value| value.get("policies"))
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                Analysis::Codebase => config
                    .source
                    .get("architecture")
                    .map(ToString::to_string)
                    .unwrap_or_default(),
            };
            (
                analysis_name.into(),
                reforge_schema::AnalysisProvenance {
                    config_digest: provenance_digest("analysis-config", &[analysis_value]),
                    policy_digest: provenance_digest(
                        "analysis-policy",
                        &[
                            policy_value,
                            config
                                .rules
                                .enforced
                                .iter()
                                .cloned()
                                .collect::<Vec<_>>()
                                .join("|"),
                        ],
                    ),
                },
            )
        })
        .collect()
}

fn rule_provenance(config: &Config) -> BTreeMap<String, reforge_schema::RuleProvenance> {
    crate::detectors::manifest::rule_registry()
        .iter()
        .filter(|spec| {
            config
                .enabled
                .iter()
                .any(|analysis| analysis.as_str() == spec.analysis)
        })
        .map(|spec| {
            let analysis_config = config
                .source
                .get(&spec.analysis)
                .map(ToString::to_string)
                .unwrap_or_default();
            let mut eval_parts = vec![
                spec.rule.clone(),
                analysis_config,
                config
                    .rule_enabled(&spec.rule, spec.default_enabled)
                    .to_string(),
                config.rule_enforced(&spec.rule).to_string(),
            ];
            if spec.kind == Rule::ArchitectureContract {
                eval_parts.push(
                    config
                        .source
                        .get("architecture")
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                );
            }
            (
                spec.rule.clone(),
                reforge_schema::RuleProvenance {
                    semantic_version: spec.semantic_version.clone(),
                    evaluation_digest: provenance_digest("rule-evaluation", &eval_parts),
                },
            )
        })
        .collect()
}

fn provenance_digest(label: &str, values: &[String]) -> String {
    use sha2::{Digest, Sha256};

    let mut hash = Sha256::new();
    hash.update(label.as_bytes());
    hash.update([0]);
    for value in values {
        hash.update(value.as_bytes());
        hash.update([0]);
    }
    format!("rp7-{}", hex::encode(hash.finalize()))[..24].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_digest_distinguishes_boolean_flag_combinations() {
        let mut hidden_only = Config::defaults();
        hidden_only.apply_scope_overrides(true, false, false, false, &[]);

        let mut exclude_tests_only = Config::defaults();
        exclude_tests_only.apply_scope_overrides(false, false, false, true, &[]);

        let dummy_run = RunResult {
            ignore_policy_digest: "digest".into(),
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
            suppression_summary: crate::model::SuppressionSummary::default(),
            flow_analysis: crate::model::FlowAnalysisSummary::default(),
            parse_failures: Vec::new(),
            source_failures: Vec::new(),
            rule_execution: BTreeMap::new(),
            detected_evidence: Vec::new(),
        };

        assert_ne!(
            report_provenance(&dummy_run, &hidden_only).scope_digest,
            report_provenance(&dummy_run, &exclude_tests_only).scope_digest
        );
    }
}
