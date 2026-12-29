use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::api::config::{Analysis, Config};
use crate::execution::EffectiveConfig;
use crate::model::RunResult;

pub(super) fn report_provenance(
    run: &RunResult,
    config: &Config,
) -> reforge_schema::ReportProvenance {
    let effective = config.resolved_config(PathBuf::from("."), true);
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
    effective: &crate::config::ResolvedConfig,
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
    effective: &crate::config::ResolvedConfig,
) -> BTreeMap<String, reforge_schema::AnalysisProvenance> {
    config
        .enabled
        .iter()
        .map(|analysis| {
            let analysis_name = analysis.as_str();
            let config_values = match *analysis {
                Analysis::Codebase => normalized_codebase_config_values(&effective.args),
            };
            let policy_value = match *analysis {
                Analysis::Codebase => normalized_architecture_policy(&effective.architecture),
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
    effective: &crate::config::ResolvedConfig,
) -> BTreeMap<String, reforge_schema::RuleProvenance> {
    crate::manifest::rule_registry()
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
            eval_parts.extend(effective_rule_parameters(spec.config_binding, effective));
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
    binding: crate::model::RuleConfigBinding,
    effective: &crate::config::ResolvedConfig,
) -> Vec<String> {
    use crate::model::RuleConfigBinding as B;
    match binding {
        B::None => Vec::new(),
        B::Architecture => vec![normalized_architecture_policy(&effective.architecture)],
        _ => codebase_rule_parameters(binding, &effective.args),
    }
}

fn codebase_rule_parameters(
    binding: crate::model::RuleConfigBinding,
    args: &EffectiveConfig,
) -> Vec<String> {
    use crate::model::RuleConfigBinding as B;
    let thresholds = &args.thresholds;
    match binding {
        B::LargeFile => vec![format!("max_file_lines={}", thresholds.max_file_lines)],
        B::DuplicateFile => vec![format!(
            "min_duplicate_file_lines={}",
            args.min_duplicate_file_lines
        )],
        B::LongFunction => vec![format!(
            "max_function_lines={}",
            thresholds.max_function_lines
        )],
        B::ComplexFunction => vec![format!(
            "max_function_complexity={}",
            thresholds.max_function_complexity
        )],
        B::DeepNesting => vec![format!(
            "max_nesting_depth={}",
            thresholds.max_nesting_depth
        )],
        B::LargeType => vec![
            format!("max_type_lines={}", thresholds.max_type_lines),
            format!("max_type_members={}", thresholds.max_type_members),
        ],
        _ => Vec::new(),
    }
}

fn normalized_codebase_config_values(args: &EffectiveConfig) -> Vec<String> {
    // Excludes churn fields since churn does not govern any analysis rule.
    let thresholds = &args.thresholds;
    vec![
        format!("max_file_lines={}", thresholds.max_file_lines),
        format!("min_duplicate_file_lines={}", args.min_duplicate_file_lines),
        format!("max_function_lines={}", thresholds.max_function_lines),
        format!(
            "max_function_complexity={}",
            thresholds.max_function_complexity
        ),
        format!("max_nesting_depth={}", thresholds.max_nesting_depth),
        format!("max_type_lines={}", thresholds.max_type_lines),
        format!("max_type_members={}", thresholds.max_type_members),
    ]
}

fn normalized_architecture_policy(arch: &crate::config::ArchitectureConfig) -> String {
    let mut normalized = arch.clone();
    // Surface ratchets are evaluated only by `reforge check`, not `reforge analyze`.
    normalized.ratchets = Default::default();
    for layer in &mut normalized.layers {
        layer.from.sort();
        layer.forbid_import.sort();
        layer.forbid_call.sort();
        layer.exempt.sort();
    }
    normalized.layers.sort_by(|a, b| a.name.cmp(&b.name));
    for cap in &mut normalized.capabilities {
        cap.owner_paths.sort();
        cap.scope.sort();
        cap.exempt.sort();
        cap.forbid_imports.sort();
        cap.forbid_calls.sort();
        for pattern in &mut cap.forbid_ast_patterns {
            match pattern {
                crate::config::CapabilityAstPatternConfig::DelimiterScannerLoop {
                    literals,
                    ..
                } => literals.sort(),
                crate::config::CapabilityAstPatternConfig::LinePrefixParser {
                    prefixes, ..
                } => prefixes.sort(),
                crate::config::CapabilityAstPatternConfig::UntypedKeyAccess { keys, .. } => {
                    keys.sort()
                }
            }
        }
    }
    normalized.capabilities.sort_by(|a, b| a.name.cmp(&b.name));
    serde_json::to_string(&normalized).unwrap_or_default()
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
            "version = 2\n[analysis]\nenabled = [\"codebase\"]\n[codebase]\npreset = \"balanced\"\nchurn = \"auto\"\n",
        )
        .unwrap();
        let with_churn_off_and_explicit_default = Config::parse_toml(
            "version = 2\n[analysis]\nenabled = [\"codebase\"]\n[codebase]\nmax-file-lines = 2000\nchurn = \"off\"\nchurn-window-days = 30\n",
        )
        .unwrap();

        let p_base = report_provenance(&run, &baseline);
        let p_same = report_provenance(&run, &with_churn_off_and_explicit_default);
        assert_eq!(p_base, p_same);

        let changed_file_limit = Config::parse_toml(
            "version = 2\n[analysis]\nenabled = [\"codebase\"]\n[codebase]\nmax-file-lines = 500\n",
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
    }

    #[test]
    fn architecture_capabilities_perturb_and_normalize_policy_digest() {
        let run = dummy_run();
        let base =
            Config::parse_toml("version = 2\n[analysis]\nenabled = [\"codebase\"]\n").unwrap();
        let order_a = Config::parse_toml(
            r#"
version = 2
[analysis]
enabled = ["codebase"]

[[architecture.capabilities]]
name = "alpha"
owner-paths = ["src/a/**"]
forbid-calls = ["raw_parse"]

[[architecture.capabilities]]
name = "beta"
owner-paths = ["src/b/**"]
forbid-ast-patterns = [
  { kind = "untyped-key-access", keys = ["k1", "k2", "k3"], min-keys = 3 },
]
"#,
        )
        .unwrap();
        let order_b = Config::parse_toml(
            r#"
version = 2
[analysis]
enabled = ["codebase"]

[[architecture.capabilities]]
name = "beta"
owner-paths = ["src/b/**"]
forbid-ast-patterns = [
  { kind = "untyped-key-access", keys = ["k1", "k2", "k3"], min-keys = 3 },
]

[[architecture.capabilities]]
name = "alpha"
owner-paths = ["src/a/**"]
forbid-calls = ["raw_parse"]
"#,
        )
        .unwrap();

        let p_base = report_provenance(&run, &base);
        let p_a = report_provenance(&run, &order_a);
        let p_b = report_provenance(&run, &order_b);
        assert_ne!(
            p_base.analyses["codebase"].policy_digest,
            p_a.analyses["codebase"].policy_digest
        );
        assert_ne!(
            p_base.rules["reforge.codebase.architecture_contract"].evaluation_digest,
            p_a.rules["reforge.codebase.architecture_contract"].evaluation_digest
        );
        assert_eq!(p_a, p_b);
    }
}
