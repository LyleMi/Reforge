use std::collections::BTreeMap;

use crate::config::{Analysis, Config};
use crate::execution::{ThresholdField, ThresholdSettings};
use crate::model::RunResult;

pub(super) fn report_provenance(
    run: &RunResult,
    config: &Config,
) -> reforge_schema::ReportProvenance {
    let thresholds = config.effective_thresholds();
    let min_dup = config.effective_min_duplicate_file_lines();
    let arch_policy = config.architecture.normalized_policy();
    reforge_schema::ReportProvenance {
        identity_scheme: reforge_schema::IDENTITY_SCHEME.into(),
        scope_digest: provenance_digest("scope", &scope_values(run, config)),
        analyses: analysis_provenance(config, &thresholds, min_dup, &arch_policy),
        rules: rule_provenance(config, &thresholds, min_dup, &arch_policy),
    }
}

fn scope_values(run: &RunResult, config: &Config) -> Vec<String> {
    let mut values = vec![
        format!("include_hidden={}", config.scope.include_hidden),
        format!("include_generated={}", config.scope.include_generated),
        format!("no_gitignore={}", config.scope.no_gitignore),
        format!("exclude_tests={}", config.scope.exclude_tests),
        format!("ignore_policy_digest={}", run.ignore_policy_digest),
    ];
    values.extend(config.suppressions.iter().map(|entry| {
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
    values.sort();
    values.dedup();
    values
}

fn analysis_provenance(
    config: &Config,
    thresholds: &ThresholdSettings,
    min_dup: usize,
    arch_policy: &str,
) -> BTreeMap<String, reforge_schema::AnalysisProvenance> {
    config
        .enabled
        .iter()
        .map(|analysis| {
            let name = analysis.as_str();
            let config_values = match *analysis {
                Analysis::Codebase => normalized_codebase_config_values(thresholds, min_dup),
            };
            let policy_value = match *analysis {
                Analysis::Codebase => arch_policy.to_owned(),
            };
            let mut enforced: Vec<&str> = config
                .rules
                .enforced()
                .iter()
                .filter(|&&kind| {
                    config.rule_enforced(kind) && crate::manifest::analysis_name(kind) == name
                })
                .map(|kind| kind.rule_id())
                .collect();
            enforced.sort_unstable();
            let enforced = enforced.join("|");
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
    thresholds: &ThresholdSettings,
    min_dup: usize,
    arch_policy: &str,
) -> BTreeMap<String, reforge_schema::RuleProvenance> {
    crate::manifest::rule_registry()
        .iter()
        .filter(|spec| crate::config::owner_selected(&config.enabled, spec.kind))
        .map(|spec| {
            let mut parts = vec![
                spec.rule.to_owned(),
                config.rule_enabled(spec.kind).to_string(),
                config.rule_enforced(spec.kind).to_string(),
            ];
            parts.extend(effective_rule_parameters(
                spec.config_binding,
                thresholds,
                min_dup,
                arch_policy,
            ));
            (
                spec.rule.to_owned(),
                reforge_schema::RuleProvenance {
                    semantic_version: spec.semantic_version.to_owned(),
                    evaluation_digest: provenance_digest("rule-evaluation", &parts),
                },
            )
        })
        .collect()
}

fn effective_rule_parameters(
    binding: crate::model::RuleConfigBinding,
    thresholds: &ThresholdSettings,
    min_dup: usize,
    arch_policy: &str,
) -> Vec<String> {
    use crate::model::RuleConfigBinding as B;
    match binding {
        B::None => Vec::new(),
        B::Architecture => vec![arch_policy.to_owned()],
        B::DuplicateFile => vec![format!("min_duplicate_file_lines={min_dup}")],
        B::Thresholds(fields) => fields
            .iter()
            .map(|&field| format_threshold_param(field, thresholds))
            .collect(),
    }
}

fn format_threshold_param(field: ThresholdField, thresholds: &ThresholdSettings) -> String {
    format!("{}={}", field.provenance_key(), field.get(thresholds))
}

fn normalized_codebase_config_values(
    thresholds: &ThresholdSettings,
    min_dup: usize,
) -> Vec<String> {
    let mut values: Vec<String> = ThresholdField::ALL
        .iter()
        .map(|&field| format_threshold_param(field, thresholds))
        .collect();
    values.push(format!("min_duplicate_file_lines={min_dup}"));
    values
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
    let hex_digest = hex::encode(hash.finalize());
    format!("rp7-{}", &hex_digest[..20])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(body: &str) -> Config {
        Config::parse_toml(&format!("version = 2\n{body}\n")).unwrap()
    }

    #[test]
    fn provenance_isolates_per_rule_config_and_normalizes_scope_and_architecture_policy() {
        let run = RunResult {
            ignore_policy_digest: "digest".into(),
            ..Default::default()
        };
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
        dis_enf.rules.insert_enforced(crate::model::Rule::LargeFile);
        dis_enf.rules.insert_disabled(crate::model::Rule::LargeFile);
        let mut dis = Config::defaults();
        dis.rules.insert_disabled(crate::model::Rule::LargeFile);
        assert_eq!(
            report_provenance(&run, &dis_enf).analyses["codebase"].policy_digest,
            report_provenance(&run, &dis).analyses["codebase"].policy_digest
        );
    }
}
