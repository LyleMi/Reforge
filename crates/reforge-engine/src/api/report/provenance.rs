use super::*;

pub(super) fn report_provenance(
    run: &RunResult,
    config: &Config,
) -> reforge_schema::ReportProvenance {
    let effective = crate::scan::config::effective_scan_config_with(
        &config.effective_config(PathBuf::from("."), true),
        Some(&config.engine),
    )
    .expect("validated config must resolve effective settings");
    reforge_schema::ReportProvenance {
        identity_scheme: reforge_schema::IDENTITY_SCHEME.into(),
        scope_digest: provenance_digest("scope", &scope_values(run, config, &effective)),
        analyses: analysis_provenance(config, &effective),
        rules: rule_provenance(config, &effective),
    }
}

fn scope_values(
    run: &RunResult,
    config: &Config,
    effective: &crate::scan::config::ResolvedConfig,
) -> Vec<String> {
    let mut values = vec![
        format!("include_hidden={}", config.scope.include_hidden),
        format!("include_generated={}", config.scope.include_generated),
        format!("no_gitignore={}", config.scope.no_gitignore),
        format!("exclude_tests={}", config.scope.exclude_tests),
        format!("ignore_policy_digest={}", run.ignore_policy_digest),
    ];
    let mut suppressions = effective
        .suppressions
        .iter()
        .map(|entry| {
            let rule = entry
                .rule
                .as_deref()
                .or(entry.kind.as_deref())
                .unwrap_or("*");
            let path = crate::pathing::normalize_path_text(&entry.path);
            let line = entry.line.map(|n| n.to_string()).unwrap_or_default();
            format!("suppression={rule}|{path}|{line}")
        })
        .collect::<Vec<_>>();
    suppressions.sort();
    suppressions.dedup();
    values.extend(suppressions);

    let mut ignore_paths = config
        .scope
        .ignore_paths
        .iter()
        .map(|path| format!("ignore_path={}", crate::pathing::normalize_path_text(path)))
        .collect::<Vec<_>>();
    ignore_paths.sort();
    ignore_paths.dedup();
    values.extend(ignore_paths);
    values.sort();
    values
}

fn analysis_provenance(
    config: &Config,
    effective: &crate::scan::config::ResolvedConfig,
) -> BTreeMap<String, reforge_schema::AnalysisProvenance> {
    config
        .enabled
        .iter()
        .map(|analysis| {
            let analysis_name = analysis.as_str();
            let config_values = match *analysis {
                Analysis::Codebase => normalized_codebase_config_values(&effective.args),
                Analysis::Dataflow => normalized_dataflow_config_values(&effective.data_flow),
            };
            let policy_value = match *analysis {
                Analysis::Codebase => normalized_architecture_policy(&effective.architecture),
                Analysis::Dataflow => normalized_dataflow_policies(&effective.data_flow),
            };
            let enforced_for_analysis = config
                .rules
                .enforced
                .iter()
                .filter(|rule| {
                    rule.strip_prefix("reforge.")
                        .and_then(|rest| rest.split_once('.'))
                        .is_some_and(|(owner, _)| owner == analysis_name)
                })
                .cloned()
                .collect::<Vec<_>>()
                .join("|");
            (
                analysis_name.into(),
                reforge_schema::AnalysisProvenance {
                    config_digest: provenance_digest("analysis-config", &config_values),
                    policy_digest: provenance_digest(
                        "analysis-policy",
                        &[policy_value, enforced_for_analysis],
                    ),
                },
            )
        })
        .collect()
}

fn rule_provenance(
    config: &Config,
    effective: &crate::scan::config::ResolvedConfig,
) -> BTreeMap<String, reforge_schema::RuleProvenance> {
    crate::detectors::manifest::rule_registry()
        .iter()
        .filter(|spec| {
            config
                .enabled
                .iter()
                .any(|analysis| analysis.as_str() == spec.analysis)
        })
        .map(|spec| {
            let mut eval_parts = vec![
                spec.rule.clone(),
                config
                    .rule_enabled(&spec.rule, spec.default_enabled)
                    .to_string(),
                config.rule_enforced(&spec.rule).to_string(),
            ];
            eval_parts.extend(effective_rule_parameters(spec.kind, effective));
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

/// Hash ONLY the normalized effective config parameters that govern a given rule.
/// Unrelated keys (such as `codebase.churn` or thresholds of other rules) never
/// perturb this rule's evaluation digest.
fn effective_rule_parameters(
    kind: Rule,
    effective: &crate::scan::config::ResolvedConfig,
) -> Vec<String> {
    match kind {
        Rule::ArchitectureContract => {
            vec![normalized_architecture_policy(&effective.architecture)]
        }
        Rule::AdapterFlowBypass | Rule::ExcessiveRelay | Rule::FlowFanOut => {
            dataflow_rule_parameters(kind, &effective.data_flow)
        }
        _ => codebase_rule_parameters(kind, &effective.args),
    }
}

fn dataflow_rule_parameters(kind: Rule, df: &crate::scan::config::DataFlowConfig) -> Vec<String> {
    let mut params = normalized_dataflow_search_values(df);
    match kind {
        Rule::AdapterFlowBypass => params.push(normalized_dataflow_policies(df)),
        Rule::ExcessiveRelay => params.extend([
            format!("min_function_hops={}", df.min_function_hops),
            format!("min_module_hops={}", df.min_module_hops),
            format!("min_relay_percent={}", df.min_relay_percent),
        ]),
        Rule::FlowFanOut => params.extend([
            format!("min_sinks={}", df.min_sinks),
            format!("min_modules={}", df.min_modules),
        ]),
        _ => {}
    }
    params
}

fn codebase_rule_parameters(kind: Rule, args: &EffectiveConfig) -> Vec<String> {
    match kind {
        Rule::LargeFile => vec![format!("max_file_lines={}", args.max_file_lines)],
        Rule::LargeDirectory | Rule::DirectoryDrift | Rule::GenericBucketDrift => {
            vec![format!("max_dir_files={}", args.max_dir_files)]
        }
        Rule::DuplicateFile => vec![format!(
            "min_duplicate_file_lines={}",
            args.min_duplicate_file_lines
        )],
        Rule::SimilarFunctions => vec![
            format!("min_similar_functions={}", args.min_similar_functions),
            format!("min_function_tokens={}", args.min_function_tokens),
            format!("function_similarity={:.6}", args.function_similarity),
        ],
        Rule::LongFunction => vec![format!("max_function_lines={}", args.max_function_lines)],
        Rule::ComplexFunction => vec![format!(
            "max_function_complexity={}",
            args.max_function_complexity
        )],
        Rule::DeepNesting => vec![format!("max_nesting_depth={}", args.max_nesting_depth)],
        Rule::ManyParameters => vec![format!(
            "max_function_parameters={}",
            args.max_function_parameters
        )],
        Rule::LargeType => vec![
            format!("max_type_lines={}", args.max_type_lines),
            format!("max_type_members={}", args.max_type_members),
        ],
        Rule::LargePublicSurface => vec![format!("max_public_items={}", args.max_public_items)],
        Rule::ImportHeavyFile => vec![format!("max_imports={}", args.max_imports)],
        Rule::FunctionProliferation => vec![
            format!(
                "max_functions_per_file={}",
                args.function_proliferation.max_functions_per_file
            ),
            format!(
                "max_functions_per_100_lines={}",
                args.function_proliferation.max_functions_per_100_lines
            ),
            format!(
                "max_small_function_ratio={}",
                args.function_proliferation.max_small_function_ratio
            ),
        ],
        Rule::LowModuleCohesion => vec![
            format!("min_module_functions={}", args.min_module_functions),
            format!(
                "min_clustered_function_percent={}",
                args.min_clustered_function_percent
            ),
        ],
        Rule::RepeatedLiteral | Rule::RepeatedErrorPattern | Rule::ConfigKeyDrift => vec![format!(
            "min_repeated_literal_occurrences={}",
            args.min_repeated_literal_occurrences
        )],
        Rule::DataClump
        | Rule::TestDuplication
        | Rule::ParallelImplementation
        | Rule::ShadowedAbstraction
        | Rule::DuplicateTypeShape
        | Rule::FixtureFactoryDrift => vec![format!(
            "min_data_clump_occurrences={}",
            args.min_data_clump_occurrences
        )],
        _ => Vec::new(),
    }
}

fn normalized_codebase_config_values(args: &EffectiveConfig) -> Vec<String> {
    // Excludes churn fields since churn does not govern any analysis rule.
    vec![
        format!("max_file_lines={}", args.max_file_lines),
        format!("min_duplicate_file_lines={}", args.min_duplicate_file_lines),
        format!("max_dir_files={}", args.max_dir_files),
        format!("min_similar_functions={}", args.min_similar_functions),
        format!("min_function_tokens={}", args.min_function_tokens),
        format!("function_similarity={:.6}", args.function_similarity),
        format!("max_function_lines={}", args.max_function_lines),
        format!("max_function_complexity={}", args.max_function_complexity),
        format!("max_nesting_depth={}", args.max_nesting_depth),
        format!("max_function_parameters={}", args.max_function_parameters),
        format!("max_type_lines={}", args.max_type_lines),
        format!("max_type_members={}", args.max_type_members),
        format!("max_imports={}", args.max_imports),
        format!("max_public_items={}", args.max_public_items),
        format!(
            "max_functions_per_file={}",
            args.function_proliferation.max_functions_per_file
        ),
        format!(
            "max_functions_per_100_lines={}",
            args.function_proliferation.max_functions_per_100_lines
        ),
        format!(
            "max_small_function_ratio={}",
            args.function_proliferation.max_small_function_ratio
        ),
        format!("min_module_functions={}", args.min_module_functions),
        format!(
            "min_clustered_function_percent={}",
            args.min_clustered_function_percent
        ),
        format!(
            "min_repeated_literal_occurrences={}",
            args.min_repeated_literal_occurrences
        ),
        format!(
            "min_data_clump_occurrences={}",
            args.min_data_clump_occurrences
        ),
    ]
}

fn normalized_dataflow_search_values(df: &crate::scan::config::DataFlowConfig) -> Vec<String> {
    vec![
        format!("max_function_hops={}", df.max_function_hops),
        format!("max_path_steps={}", df.max_path_steps),
        format!("max_module_hops={}", df.max_module_hops),
        format!("max_paths_per_source={}", df.max_paths_per_source),
        format!("max_sinks_per_source={}", df.max_sinks_per_source),
        format!("work_budget={}", df.work_budget),
    ]
}

fn normalized_dataflow_config_values(df: &crate::scan::config::DataFlowConfig) -> Vec<String> {
    let mut values = normalized_dataflow_search_values(df);
    values.extend([
        format!("min_function_hops={}", df.min_function_hops),
        format!("min_module_hops={}", df.min_module_hops),
        format!("min_relay_percent={}", df.min_relay_percent),
        format!("min_sinks={}", df.min_sinks),
        format!("min_modules={}", df.min_modules),
    ]);
    values
}

fn normalized_architecture_policy(arch: &crate::scan::config::ArchitectureConfig) -> String {
    let mut normalized = arch.clone();
    normalized.layers.sort_by(|a, b| a.name.cmp(&b.name));
    normalized.owners.sort_by(|a, b| a.name.cmp(&b.name));
    normalized.effects.sort_by(|a, b| a.name.cmp(&b.name));
    serde_json::to_string(&normalized).unwrap_or_default()
}

fn normalized_dataflow_policies(df: &crate::scan::config::DataFlowConfig) -> String {
    let mut boundaries = df.boundaries.clone();
    boundaries.sort_by(|a, b| a.name.cmp(&b.name));
    serde_json::to_string(&boundaries).unwrap_or_default()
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

    fn dummy_run() -> RunResult {
        RunResult {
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
        }
    }

    #[test]
    fn scope_digest_distinguishes_boolean_flag_combinations() {
        let mut hidden_only = Config::defaults();
        hidden_only.apply_scope_overrides(true, false, false, false, &[]);

        let mut exclude_tests_only = Config::defaults();
        exclude_tests_only.apply_scope_overrides(false, false, false, true, &[]);

        let run = dummy_run();
        assert_ne!(
            report_provenance(&run, &hidden_only).scope_digest,
            report_provenance(&run, &exclude_tests_only).scope_digest
        );
    }

    #[test]
    fn provenance_ignores_churn_and_hashes_normalized_per_rule_config() {
        let run = dummy_run();
        let baseline = Config::parse_toml(
            "version = 2\n[analysis]\nenabled = [\"codebase\", \"dataflow\"]\n[codebase]\npreset = \"balanced\"\nchurn = \"auto\"\n",
        )
        .unwrap();
        let with_churn_off_and_explicit_default = Config::parse_toml(
            "version = 2\n[analysis]\nenabled = [\"codebase\", \"dataflow\"]\n[codebase]\nmax-file-lines = 800\nchurn = \"off\"\nchurn-window-days = 30\n",
        )
        .unwrap();

        let p_base = report_provenance(&run, &baseline);
        let p_same = report_provenance(&run, &with_churn_off_and_explicit_default);
        assert_eq!(p_base, p_same);

        let changed_file_limit = Config::parse_toml(
            "version = 2\n[analysis]\nenabled = [\"codebase\", \"dataflow\"]\n[codebase]\nmax-file-lines = 500\n",
        )
        .unwrap();
        let p_file = report_provenance(&run, &changed_file_limit);
        assert_ne!(
            p_base.rules["reforge.codebase.large_file"],
            p_file.rules["reforge.codebase.large_file"]
        );
        assert_eq!(
            p_base.rules["reforge.codebase.long_function"],
            p_file.rules["reforge.codebase.long_function"]
        );
        assert_eq!(
            p_base.analyses["dataflow"],
            p_file.analyses["dataflow"]
        );
    }

    #[test]
    fn codebase_enforced_rules_do_not_perturb_dataflow_policy_digest() {
        let run = dummy_run();
        let base = Config::parse_toml(
            "version = 2\n[analysis]\nenabled = [\"codebase\", \"dataflow\"]\n",
        )
        .unwrap();
        let mut with_enforced = base.clone();
        with_enforced
            .rules
            .enforced
            .insert("reforge.codebase.large_file".into());

        let p_base = report_provenance(&run, &base);
        let p_enforced = report_provenance(&run, &with_enforced);
        assert_ne!(
            p_base.analyses["codebase"].policy_digest,
            p_enforced.analyses["codebase"].policy_digest
        );
        assert_eq!(
            p_base.analyses["dataflow"].policy_digest,
            p_enforced.analyses["dataflow"].policy_digest
        );
    }
}
