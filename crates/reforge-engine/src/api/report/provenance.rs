use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::api::config::{Analysis, Config};
use crate::execution::{EffectiveConfig, ThresholdField, ThresholdSettings};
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
    values.extend(effective.suppressions.iter().map(|entry| {
        let path = crate::pathing::normalize_control_path(&entry.path);
        let line = entry.line.map(|n| n.to_string()).unwrap_or_default();
        format!("suppression={}|{path}|{line}", entry.rule.rule_id())
    }));
    values.extend(config.scope.ignore_paths.iter().map(|path| {
        format!(
            "ignore_path={}",
            crate::pathing::normalize_glob_pattern(path)
        )
    }));
    sort_and_dedup(&mut values);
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
            let name = analysis.as_str();
            let config_values = match *analysis {
                Analysis::Codebase => normalized_codebase_config_values(&effective.args),
            };
            let policy_value = match *analysis {
                Analysis::Codebase => normalized_architecture_policy(&effective.architecture),
            };
            let enforced = config
                .rules
                .enforced
                .iter()
                .filter(|rule| {
                    config.rule_enforced(rule)
                        && rule
                            .strip_prefix("reforge.")
                            .and_then(|rest| rest.split_once('.'))
                            .is_some_and(|(owner, _)| owner == name)
                })
                .cloned()
                .collect::<Vec<_>>()
                .join("|");
            (
                name.into(),
                reforge_schema::AnalysisProvenance {
                    config_digest: provenance_digest("analysis-config", &config_values),
                    policy_digest: provenance_digest("analysis-policy", &[policy_value, enforced]),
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
        .filter(|spec| config.enabled.iter().any(|a| a.as_str() == spec.analysis))
        .map(|spec| {
            let mut parts = vec![
                spec.rule.clone(),
                config
                    .rule_enabled(&spec.rule, spec.default_enabled)
                    .to_string(),
                config.rule_enforced(&spec.rule).to_string(),
            ];
            parts.extend(effective_rule_parameters(spec.config_binding, effective));
            (
                spec.rule.clone(),
                reforge_schema::RuleProvenance {
                    semantic_version: spec.semantic_version.clone(),
                    evaluation_digest: provenance_digest("rule-evaluation", &parts),
                },
            )
        })
        .collect()
}

fn effective_rule_parameters(
    binding: crate::model::RuleConfigBinding,
    effective: &crate::config::ResolvedConfig,
) -> Vec<String> {
    use crate::model::RuleConfigBinding as B;
    let t = &effective.args.thresholds;
    match binding {
        B::None => Vec::new(),
        B::Architecture => vec![normalized_architecture_policy(&effective.architecture)],
        B::LargeFile => vec![format_threshold_param(ThresholdField::FileLines, t)],
        B::DuplicateFile => vec![format!(
            "min_duplicate_file_lines={}",
            effective.args.min_duplicate_file_lines
        )],
        B::LongFunction => vec![format_threshold_param(ThresholdField::FunctionLines, t)],
        B::ComplexFunction => vec![format_threshold_param(
            ThresholdField::FunctionComplexity,
            t,
        )],
        B::DeepNesting => vec![format_threshold_param(ThresholdField::NestingDepth, t)],
        B::LargeType => vec![
            format_threshold_param(ThresholdField::TypeLines, t),
            format_threshold_param(ThresholdField::TypeMembers, t),
        ],
    }
}

fn format_threshold_param(field: ThresholdField, thresholds: &ThresholdSettings) -> String {
    format!("{}={}", field.provenance_key(), field.get(thresholds))
}

fn normalized_codebase_config_values(args: &EffectiveConfig) -> Vec<String> {
    let mut values: Vec<String> = ThresholdField::ALL
        .iter()
        .map(|&field| format_threshold_param(field, &args.thresholds))
        .collect();
    values.push(format!(
        "min_duplicate_file_lines={}",
        args.min_duplicate_file_lines
    ));
    values
}

fn sort_and_dedup<T: Ord>(items: &mut Vec<T>) {
    items.sort();
    items.dedup();
}

fn normalize_glob_list(items: &mut Vec<String>) {
    for item in items.iter_mut() {
        *item = crate::pathing::normalize_glob_pattern(item);
    }
    sort_and_dedup(items);
}

fn ast_pattern_sort_key(
    pattern: &crate::config::CapabilityAstPatternConfig,
) -> (u8, usize, &[String]) {
    use crate::config::CapabilityAstPatternConfig as P;
    match pattern {
        P::DelimiterScannerLoop {
            literals,
            min_literals,
        } => (0, *min_literals, literals),
        P::LinePrefixParser {
            prefixes,
            min_prefixes,
        } => (1, *min_prefixes, prefixes),
        P::UntypedKeyAccess { keys, min_keys } => (2, *min_keys, keys),
    }
}

fn normalized_architecture_policy(arch: &crate::config::ArchitectureConfig) -> String {
    use crate::config::CapabilityAstPatternConfig as P;
    let mut normalized = arch.clone();
    normalized.ratchets = Default::default();
    for layer in &mut normalized.layers {
        normalize_glob_list(&mut layer.from);
        sort_and_dedup(&mut layer.forbid_import);
        sort_and_dedup(&mut layer.forbid_call);
        normalize_glob_list(&mut layer.exempt);
    }
    normalized.layers.sort_by(|a, b| a.name.cmp(&b.name));
    for cap in &mut normalized.capabilities {
        normalize_glob_list(&mut cap.owner_paths);
        normalize_glob_list(&mut cap.scope);
        normalize_glob_list(&mut cap.exempt);
        sort_and_dedup(&mut cap.forbid_imports);
        sort_and_dedup(&mut cap.forbid_calls);
        for pattern in &mut cap.forbid_ast_patterns {
            match pattern {
                P::DelimiterScannerLoop { literals: list, .. }
                | P::LinePrefixParser { prefixes: list, .. }
                | P::UntypedKeyAccess { keys: list, .. } => sort_and_dedup(list),
            }
        }
        cap.forbid_ast_patterns
            .sort_by(|a, b| ast_pattern_sort_key(a).cmp(&ast_pattern_sort_key(b)));
        cap.forbid_ast_patterns.dedup();
    }
    normalized.capabilities.sort_by(|a, b| a.name.cmp(&b.name));
    serde_json::to_string(&normalized).expect("ArchitectureConfig is JSON-serializable")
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

    fn cfg(body: &str) -> Config {
        Config::parse_toml(&format!("version = 2\n{body}\n")).unwrap()
    }

    #[test]
    fn provenance_isolates_per_rule_config_and_normalizes_scope_and_architecture_policy() {
        let run = dummy_run();
        let mut hidden = Config::defaults();
        hidden.apply_scope_overrides(&crate::api::ScopeOverrides {
            include_hidden: true,
            ..Default::default()
        });
        let mut no_tests = Config::defaults();
        no_tests.apply_scope_overrides(&crate::api::ScopeOverrides {
            exclude_tests: true,
            ..Default::default()
        });
        assert_ne!(
            report_provenance(&run, &hidden).scope_digest,
            report_provenance(&run, &no_tests).scope_digest
        );

        let p_base = report_provenance(&run, &cfg("[codebase]\npreset = \"balanced\""));
        assert_eq!(
            p_base,
            report_provenance(&run, &cfg("[codebase]\nmax-file-lines = 2000"))
        );
        let p_file = report_provenance(&run, &cfg("[codebase]\nmax-file-lines = 500"));
        assert_ne!(
            p_base.rules["reforge.codebase.large_file"],
            p_file.rules["reforge.codebase.large_file"]
        );
        assert_eq!(
            p_base.rules["reforge.codebase.long_function"],
            p_file.rules["reforge.codebase.long_function"]
        );

        let canonical = cfg(r#"
[scope]
ignore-paths = ["vendor/**", "dist"]
[[suppressions]]
rule = "reforge.codebase.large_file"
path = "src/big.rs"
reason = "legacy"
[[architecture.layers]]
name = "core"
from = ["src/core/**"]
forbid-import = ["src/cli"]
[[architecture.capabilities]]
name = "alpha"
owner-paths = ["src/a/**", "src/b/**"]
forbid-calls = ["raw_parse"]
forbid-ast-patterns = [{ kind = "line-prefix-parser", prefixes = ["fn ", "use ", "mod "], min-prefixes = 3 }]
"#);
        let equivalent = cfg(r#"
[scope]
ignore-paths = ["/dist/", "./vendor/**/"]
[[suppressions]]
rule = "reforge.codebase.large_file"
path = "./src\\big.rs/"
reason = "legacy"
[[architecture.layers]]
name = "core"
from = ["./src\\core/**/"]
forbid-import = ["src/cli"]
[[architecture.capabilities]]
name = "alpha"
owner-paths = ["src/b/**", "./src\\a/**/", "src/a/**"]
forbid-calls = ["raw_parse", "raw_parse"]
forbid-ast-patterns = [{ kind = "line-prefix-parser", prefixes = ["use ", "fn ", "mod ", "fn "], min-prefixes = 3 }]
"#);
        let p_canon = report_provenance(&run, &canonical);
        assert_ne!(
            p_base.analyses["codebase"].policy_digest,
            p_canon.analyses["codebase"].policy_digest
        );
        assert_eq!(p_canon, report_provenance(&run, &equivalent));

        let mut dis_enf = Config::defaults();
        dis_enf
            .rules
            .enforced
            .insert("reforge.codebase.large_file".into());
        dis_enf
            .rules
            .disabled
            .insert("reforge.codebase.large_file".into());
        let mut dis = Config::defaults();
        dis.rules
            .disabled
            .insert("reforge.codebase.large_file".into());
        assert_eq!(
            report_provenance(&run, &dis_enf).analyses["codebase"].policy_digest,
            report_provenance(&run, &dis).analyses["codebase"].policy_digest
        );
    }
}
