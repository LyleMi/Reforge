use super::*;
use reforge_schema::{ANALYSIS_CODEBASE, CoverageStatus};

#[test]
fn typed_config_defaults_and_rejects_unknown_or_removed_keys() {
    let config = Config::defaults();
    assert_eq!(config.enabled(), &BTreeSet::from([Analysis::Codebase]));
    let unknown = Config::parse_toml("version = 2\n[scope]\ninclude-hiddden = true\n").unwrap_err();
    assert!(unknown.to_string().contains("scope.include-hiddden"));
    let removed =
        Config::parse_toml("version = 2\n[analysis]\nlenses = [\"structure\"]\n").unwrap_err();
    assert_eq!(
        removed.to_string(),
        "`analysis.lenses` was removed; use `analysis.enabled`"
    );
    let removed = Config::parse_toml(
        "version = 2\n[analysis]\nenabled = [\"codebase\"]\n[structure]\nmax-file-lines = 10\n",
    )
    .unwrap_err();
    assert!(
        removed
            .to_string()
            .contains("unknown configuration key `structure`")
    );
}

#[test]
fn rule_selection_requires_complete_unique_non_conflicting_ids() {
    let enabled =
        Config::parse_toml("version = 2\n[rules]\nenable = [\"reforge.codebase.large_file\"]\n")
            .unwrap();
    assert!(
        enabled
            .rules
            .enabled
            .contains("reforge.codebase.large_file")
    );

    for (input, message) in [
        (
            "version = 2\n[rules]\nenable = [\"large_file\"]\n",
            "complete rule ID",
        ),
        (
            "version = 2\n[rules]\nenable = [\"reforge.codebase.not_a_rule\"]\n",
            "unknown rule",
        ),
        (
            "version = 2\n[rules]\nenable = [\"reforge.codebase.large_file\", \"reforge.codebase.large_file\"]\n",
            "duplicate rule",
        ),
        (
            "version = 2\n[rules]\nenable = [\"reforge.codebase.large_file\"]\ndisable = [\"reforge.codebase.large_file\"]\n",
            "both rules.enable and rules.disable",
        ),
    ] {
        assert!(
            Config::parse_toml(input)
                .unwrap_err()
                .to_string()
                .contains(message),
            "{input}"
        );
    }
}

#[test]
fn repository_dogfood_config_parses_without_changing_defaults() {
    assert!(Config::defaults().rules.enabled.is_empty());
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reforge.toml");
    if !path.is_file() {
        return;
    }
    let dogfood = Config::parse_toml(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(!dogfood.effective_enabled_rules().is_empty());
}

#[test]
fn rule_profiles_and_wildcards_expand_cleanly_with_disable_override() {
    let starter = Config::parse_toml("version = 2\n[rules]\nprofile = \"starter\"\n").unwrap();
    assert_eq!(starter.rule_profile(), Some("starter"));
    assert_eq!(starter.effective_enabled_rules().len(), 4);

    let guard = Config::parse_toml("version = 2\n[rules]\nprofile = \"agent-guard\"\n").unwrap();
    assert_eq!(guard.rule_profile(), Some("agent-guard"));
    assert!(
        guard
            .effective_enabled_rules()
            .contains("reforge.codebase.anti_gaming")
    );
    assert!(
        guard
            .effective_enabled_rules()
            .contains("reforge.codebase.architecture_contract")
    );

    let full_minus_dup = Config::parse_toml(
        "version = 2\n[rules]\nprofile = \"full\"\ndisable = [\"reforge.codebase.duplicate_file\"]\n",
    )
    .unwrap();
    assert_eq!(
        full_minus_dup.effective_enabled_rules().len(),
        crate::manifest::rule_registry().len() - 1
    );
    assert!(
        !full_minus_dup
            .effective_enabled_rules()
            .contains("reforge.codebase.duplicate_file")
    );

    let wildcard = Config::parse_toml(
        "version = 2\n[rules]\nenable = [\"reforge.codebase.*\"]\ndisable = [\"reforge.codebase.duplicate_file\"]\n",
    )
    .unwrap();
    let expected_codebase = crate::manifest::rule_registry()
        .iter()
        .filter(|spec| spec.analysis == ANALYSIS_CODEBASE)
        .count();
    assert_eq!(
        wildcard.effective_enabled_rules().len(),
        expected_codebase - 1
    );
    assert!(
        !wildcard
            .effective_enabled_rules()
            .contains("reforge.codebase.duplicate_file")
    );

    assert!(Config::parse_toml("version = 2\n[rules]\nprofile = \"unknown\"\n").is_err());
    assert!(
        Config::parse_toml("version = 2\n[rules]\nenable = [\"reforge.codebase.large_*\"]\n")
            .is_err()
    );
}

#[test]
fn starter_and_agent_guard_profiles_are_strictly_deterministic_stable_rules() {
    let registry: std::collections::BTreeMap<&str, crate::model::RuleMaturity> =
        crate::manifest::rule_registry()
            .iter()
            .map(|spec| (spec.rule.as_str(), spec.maturity))
            .collect();

    let starter = profile_rules("starter").expect("starter profile must exist");
    assert_eq!(
        starter,
        vec![
            "reforge.codebase.large_file",
            "reforge.codebase.long_function",
            "reforge.codebase.dependency_cycle",
            "reforge.codebase.duplicate_file",
        ]
    );
    for rule in &starter {
        assert_eq!(
            registry.get(rule.as_str()).copied(),
            Some(crate::model::RuleMaturity::Stable),
            "starter rule `{rule}` must be stable"
        );
    }

    let agent_guard = profile_rules("agent-guard").expect("agent-guard profile must exist");
    let agent_guard_set: BTreeSet<&str> = agent_guard.iter().map(String::as_str).collect();
    assert_eq!(
        agent_guard.len(),
        agent_guard_set.len(),
        "agent-guard must not contain duplicate rules"
    );
    for rule in &agent_guard {
        assert_eq!(
            registry.get(rule.as_str()).copied(),
            Some(crate::model::RuleMaturity::Stable),
            "agent-guard rule `{rule}` must be stable (zero preview noise)"
        );
    }

    let expected_stable: BTreeSet<&str> = crate::manifest::rule_registry()
        .iter()
        .filter(|spec| {
            spec.analysis == ANALYSIS_CODEBASE
                && spec.maturity == crate::model::RuleMaturity::Stable
        })
        .map(|spec| spec.rule.as_str())
        .collect();
    assert_eq!(expected_stable.len(), 11);
    assert_eq!(
        agent_guard_set, expected_stable,
        "agent-guard must equal the exact set of all 11 stable Codebase rules"
    );

    let full = profile_rules("full").expect("full profile must exist");
    assert_eq!(full.len(), crate::manifest::rule_registry().len());
    assert_eq!(full.len(), 11);
}

#[test]
fn preset_defaults_and_is_test_path_api_exports_stay_monotonic() {
    let strict = preset_defaults("strict").unwrap();
    let balanced = preset_defaults("balanced").unwrap();
    let relaxed = preset_defaults("relaxed").unwrap();
    assert!(preset_defaults("unknown").is_none());

    assert_eq!(ThresholdSettings::STRICT.max_file_lines, 1_200);
    assert_eq!(ThresholdSettings::STRICT.max_function_lines, 150);
    assert_eq!(ThresholdSettings::STRICT.max_function_complexity, 25);
    assert_eq!(ThresholdSettings::STRICT.max_nesting_depth, 6);
    assert_eq!(ThresholdSettings::STRICT.max_type_lines, 400);
    assert_eq!(ThresholdSettings::STRICT.max_type_members, 50);

    assert_eq!(ThresholdSettings::BALANCED.max_file_lines, 2_000);
    assert_eq!(ThresholdSettings::BALANCED.max_function_lines, 250);
    assert_eq!(ThresholdSettings::BALANCED.max_function_complexity, 35);
    assert_eq!(ThresholdSettings::BALANCED.max_nesting_depth, 7);
    assert_eq!(ThresholdSettings::BALANCED.max_type_lines, 600);
    assert_eq!(ThresholdSettings::BALANCED.max_type_members, 75);

    assert_eq!(ThresholdSettings::RELAXED.max_file_lines, 3_000);
    assert_eq!(ThresholdSettings::RELAXED.max_function_lines, 350);
    assert_eq!(ThresholdSettings::RELAXED.max_function_complexity, 50);
    assert_eq!(ThresholdSettings::RELAXED.max_nesting_depth, 8);
    assert_eq!(ThresholdSettings::RELAXED.max_type_lines, 900);
    assert_eq!(ThresholdSettings::RELAXED.max_type_members, 100);

    for ((sk, sv), ((bk, bv), (rk, rv))) in strict
        .integers
        .iter()
        .zip(balanced.integers.iter().zip(relaxed.integers.iter()))
    {
        assert_eq!(sk, bk);
        assert_eq!(bk, rk);
        assert!(sv < bv, "strict < balanced failed for {sk}: {sv} vs {bv}");
        assert!(bv < rv, "balanced < relaxed failed for {sk}: {bv} vs {rv}");
    }

    assert!(is_test_path(Path::new("src/FooTest.java")));
    assert!(is_test_path(Path::new("src/FooTests.cs")));
    assert!(is_test_path(Path::new("src/FooSpec.scala")));
    assert!(is_test_path(Path::new("src/foo_tests.rs")));
    assert!(!is_test_path(Path::new("src/contests.rs")));
}

#[test]
fn metrics_output_never_changes_report_function_or_type_counts() {
    let root = TestRoot::new("metrics-parity");
    root.write(
        "src/lib.rs",
        "pub struct S { pub a: i32 }\npub fn entry() { helper(); }\nfn helper() {}\n",
    );
    root.write("src/util.py", "def run():\n    return 1\n");

    let config = Config::parse_toml(
        "version = 2\n[analysis]\nenabled = [\"codebase\"]\n[rules]\nenable = [\"reforge.codebase.long_function\"]\n",
    )
    .unwrap();

    let without_metrics = root.analyze(config.clone());
    let metrics_file = root.0.join("out/metrics.json");
    let with_metrics = analyze(&AnalyzeOptions {
        root: root.0.clone(),
        config,
        reproducible: true,
        metrics_output: Some(metrics_file.clone()),
        diagnostics_output: None,
    })
    .unwrap();

    assert_eq!(
        serde_json::to_vec(&without_metrics).unwrap(),
        serde_json::to_vec(&with_metrics).unwrap(),
        "passing --metrics-output must not change the generated report"
    );
    assert!(metrics_file.is_file());
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&metrics_file).unwrap()).unwrap();
    assert_eq!(raw["functions"].as_array().unwrap().len(), 3);
    assert_eq!(raw["types"].as_array().unwrap().len(), 1);
}

struct TestRoot(PathBuf);

impl TestRoot {
    fn new(prefix: &str) -> Self {
        let root = std::env::temp_dir().join(format!("reforge-{prefix}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, content).unwrap();
        path
    }

    fn analyze(&self, config: Config) -> Report {
        analyze(&AnalyzeOptions {
            root: self.0.clone(),
            config,
            reproducible: true,
            metrics_output: None,
            diagnostics_output: None,
        })
        .unwrap()
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn every_registry_rule_has_exactly_one_analysis_owner() {
    let registry = rules(&BTreeSet::from([Analysis::Codebase]));
    let mut seen = BTreeSet::new();
    for entry in &registry {
        assert!(seen.insert(entry.rule.clone()));
        assert_eq!(entry.analysis.as_str(), "codebase");
        assert!(!entry.observation.source.is_empty());
        assert!(!entry.observation.unit.is_empty());
        let json = serde_json::to_value(entry).unwrap();
        assert!(json.get("evidence_guidance").is_none());
    }
}

#[test]
fn every_core_rule_has_a_specific_description() {
    let registry = rules(&BTreeSet::from([Analysis::Codebase]));
    let descriptions = registry
        .iter()
        .map(|entry| entry.description.as_str())
        .collect::<BTreeSet<_>>();

    assert_eq!(descriptions.len(), registry.len());
    assert!(
        descriptions
            .iter()
            .all(|description| !description.contains("refactoring evidence"))
    );
}

#[test]
fn default_toml_does_not_override_codebase_presets_or_enable_churn() {
    assert!(!Config::DEFAULT_TOML.contains("max-file-lines"));
    assert!(!Config::DEFAULT_TOML.contains("churn"));

    for (preset, expected_max_file_lines) in
        [("strict", 1_200), ("balanced", 2_000), ("relaxed", 3_000)]
    {
        let mut merged: toml::Value = toml::from_str(Config::DEFAULT_TOML).unwrap();
        merged["codebase"]["preset"] = toml::Value::String(preset.into());
        let config = Config::from_toml_value(&merged).unwrap();
        assert_eq!(
            config.effective_thresholds().max_file_lines,
            expected_max_file_lines,
            "{preset}"
        );
        let resolved = config.effective_config(PathBuf::from("."), false);
        assert_eq!(
            resolved.thresholds.max_file_lines, expected_max_file_lines,
            "{preset}"
        );
        assert_eq!(
            resolved.churn_window_days,
            Some(crate::execution::DEFAULT_CHURN_WINDOW_DAYS)
        );
    }
}

#[test]
fn scope_overrides_append_ignore_paths_without_dropping_config_entries() {
    let mut config = Config::parse_toml(
        "version = 2\n[scope]\nignore-paths = [\"vendor/**\", \"generated/**\"]\n",
    )
    .unwrap();
    config.apply_scope_overrides(
        false,
        false,
        false,
        false,
        &["generated/**".into(), "tmp/**".into()],
    );
    assert_eq!(
        config.scope_ignore_paths(),
        &["vendor/**", "generated/**", "tmp/**"]
    );
    let args = config.effective_config(PathBuf::from("."), false);
    assert_eq!(
        args.filters.ignore_paths,
        vec!["vendor/**", "generated/**", "tmp/**"]
    );
}

#[test]
fn strip_verbatim_prefix_normalizes_windows_extended_paths() {
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\?\C:\repo\src")),
        PathBuf::from(r"C:\repo\src")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\repo")),
        PathBuf::from(r"\\server\share\repo")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new("src/lib.rs")),
        PathBuf::from("src/lib.rs")
    );
}

#[test]
fn redefined_names_respect_selection_exclusions_and_analysis_isolation() {
    let root = TestRoot::new("redefinition-api");
    root.write("test_checks.py", "def check(): pass\ndef check(): pass\n");
    let cases = vec![
        ("[rules]\nenable = [\"reforge.codebase.redefined_name\"]", 1),
        (
            "[rules]\ndisable = [\"reforge.codebase.redefined_name\"]",
            0,
        ),
        (
            "[scope]\nexclude-tests = true\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]",
            0,
        ),
        (
            "[scope]\nignore-paths = [\"test_checks.py\"]\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]",
            0,
        ),
    ];
    for (settings, expected) in cases {
        let config = Config::parse_toml(&format!(
            "version = 2\n{settings}\n[codebase]\nchurn = \"off\"\n"
        ))
        .unwrap();
        let report = root.analyze(config);
        report.validate().unwrap();
        assert_eq!(report.issues.len(), expected, "{settings}");
    }
}

#[test]
fn independent_redefinition_groups_keep_distinct_report_identities() {
    let root = TestRoot::new("redefinition-groups");
    let source = "def first(): pass\ndef first(): pass\ndef second(): pass\ndef second(): pass\nclass A:\n def method(self): pass\n def method(self): pass\nclass B:\n def method(self): pass\n def method(self): pass\n";
    root.write("checks.py", source);
    let config = Config::parse_toml(
        "version = 2\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]\n[codebase]\nchurn = \"off\"\n",
    )
    .unwrap();
    let before = root.analyze(config.clone());
    before.validate().unwrap();
    assert_eq!(
        before
            .issues
            .iter()
            .map(|i| i.evidence.len())
            .sum::<usize>(),
        4
    );
    let ids = |report: &Report| {
        report
            .issues
            .iter()
            .flat_map(|i| i.evidence.iter().map(|e| e.id.clone()))
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(ids(&before).len(), 4);
    root.write("checks.py", &format!("# shifted\n\n{source}"));
    let after = root.analyze(config);
    assert_eq!(ids(&before), ids(&after));
}

#[test]
fn whole_file_copies_cover_sources_and_respect_thresholds() {
    let root = TestRoot::new("file-copies");
    for path in ["first.rs", "second.rs"] {
        root.write(path, "fn value() -> i32 { 1 }\n");
    }
    let run = |minimum| {
        root.analyze(
            Config::parse_toml(&format!(
                "version = 2\n[rules]\nenable = [\"reforge.codebase.duplicate_file\"]\n[codebase]\nchurn = \"off\"\nmin-duplicate-file-lines = {minimum}\n"
            ))
            .unwrap(),
        )
    };
    let report = run(1);
    report.validate().unwrap();
    assert_eq!(report.issues.len(), 1);
    assert_eq!(
        report.coverage["codebase"].rules["reforge.codebase.duplicate_file"].status,
        CoverageStatus::Observed
    );
    assert!(run(2).issues.is_empty());
    assert!(Config::parse_toml("version = 2\n[codebase]\nmin-duplicate-file-lines = 0\n").is_err());
}

#[test]
fn selected_detectors_preserve_evidence_and_mark_disabled_work_unobserved() {
    let root = TestRoot::new("selected-detectors");
    let source = "def check(): pass\ndef check(): pass\n";
    for file in ["shared/helpers.py", "shared/utils.py"] {
        root.write(file, source);
    }
    let selected = [
        "reforge.codebase.redefined_name",
        "reforge.codebase.duplicate_file",
    ];
    let all = crate::manifest::rule_registry()
        .iter()
        .filter(|spec| spec.analysis == "codebase")
        .map(|spec| spec.rule.as_str())
        .collect::<Vec<_>>();
    let run = |rules: &[&str]| {
        let encoded = serde_json::to_string(rules).unwrap();
        root.analyze(
            Config::parse_toml(&format!(
                "version = 2\n[rules]\nenable = {encoded}\n[codebase]\nchurn = \"off\"\nmin-duplicate-file-lines = 1\n"
            ))
            .unwrap(),
        )
    };
    let full = run(&all);
    let focused = run(&selected);
    let evidence = |report: &Report| {
        report
            .issues
            .iter()
            .flat_map(|issue| &issue.evidence)
            .filter(|e| selected.contains(&e.rule.as_str()))
            .map(|e| serde_json::to_string(e).unwrap())
            .collect::<BTreeSet<_>>()
    };
    assert!(!evidence(&focused).is_empty());
    assert_eq!(evidence(&full), evidence(&focused));
    for rule in [
        "reforge.codebase.long_function",
        "reforge.codebase.complex_function",
        "reforge.codebase.dependency_cycle",
    ] {
        let receipt = &focused.coverage["codebase"].rules[rule];
        assert_eq!(
            receipt.enabled_source,
            reforge_schema::RuleActivation::Disabled
        );
        assert_eq!(receipt.status, CoverageStatus::NotApplicable);
        assert!(receipt.observations.is_empty());
    }
}

#[test]
fn removed_dataflow_analysis_is_rejected() {
    let err =
        Config::parse_toml("version = 2\n[analysis]\nenabled = [\"dataflow\"]\n").unwrap_err();
    assert!(
        err.to_string().contains("must be codebase"),
        "unexpected error: {err}"
    );
}

#[test]
fn parse_toml_with_default_profile_applies_only_when_profile_and_enable_are_omitted() {
    let implicit = Config::parse_toml_with_default_profile(
        "version = 2\n[codebase]\npreset = \"balanced\"\n",
        "starter",
    )
    .unwrap();
    assert_eq!(implicit.rule_profile(), Some("starter"));
    assert_eq!(implicit.effective_enabled_rules().len(), 4);

    let with_disable = Config::parse_toml_with_default_profile(
        "version = 2\n[rules]\ndisable = [\"reforge.codebase.large_file\"]\n",
        "starter",
    )
    .unwrap();
    assert_eq!(with_disable.rule_profile(), Some("starter"));
    assert_eq!(with_disable.effective_enabled_rules().len(), 3);
    assert!(
        !with_disable
            .effective_enabled_rules()
            .contains("reforge.codebase.large_file")
    );

    let explicit_enable = Config::parse_toml_with_default_profile(
        "version = 2\n[rules]\nenable = [\"reforge.codebase.large_file\"]\n",
        "starter",
    )
    .unwrap();
    assert_eq!(explicit_enable.rule_profile(), None);
    assert_eq!(
        explicit_enable.effective_enabled_rules(),
        BTreeSet::from(["reforge.codebase.large_file".to_owned()])
    );

    let explicit_empty_enable =
        Config::parse_toml_with_default_profile("version = 2\n[rules]\nenable = []\n", "starter")
            .unwrap();
    assert_eq!(explicit_empty_enable.rule_profile(), None);
    assert!(explicit_empty_enable.effective_enabled_rules().is_empty());

    let explicit_profile = Config::parse_toml_with_default_profile(
        "version = 2\n[rules]\nprofile = \"agent-guard\"\n",
        "starter",
    )
    .unwrap();
    assert_eq!(explicit_profile.rule_profile(), Some("agent-guard"));
    assert!(
        explicit_profile
            .effective_enabled_rules()
            .contains(ARCHITECTURE_CONTRACT_RULE)
    );
}

#[test]
fn enable_default_check_rules_clears_profile_and_preserves_disabled_and_enforced() {
    let mut config = Config::parse_toml(
        "version = 2\n[rules]\nprofile = \"full\"\ndisable = [\"reforge.codebase.redefined_name\"]\nenforce = [\"reforge.codebase.large_file\"]\n",
    )
    .unwrap();
    assert_eq!(config.rule_profile(), Some("full"));

    config.enable_default_check_rules();

    assert_eq!(config.rule_profile(), None);
    assert!(
        config
            .disabled_rules()
            .contains("reforge.codebase.redefined_name")
    );
    assert!(
        config
            .enforced_rules()
            .contains("reforge.codebase.large_file")
    );
    let enabled = config.effective_enabled_rules();
    assert!(!enabled.contains(ARCHITECTURE_CONTRACT_RULE));
    assert!(!enabled.contains("reforge.codebase.redefined_name"));
    assert!(enabled.contains("reforge.codebase.large_file"));
    assert!(enabled.contains(ANTI_GAMING_RULE));
    assert!(!enabled.contains("reforge.codebase.debt_marker"));
    assert!(!enabled.contains("reforge.codebase.similar_functions"));
    assert!(!enabled.contains("reforge.codebase.shadowed_abstraction"));
}

#[test]
fn enable_architecture_contract_if_declared_respects_contracts_disabled_and_enforced() {
    let mut without_contracts = Config::defaults();
    assert!(!without_contracts.has_declared_architecture_contracts());
    without_contracts.enable_architecture_contract_if_declared();
    assert!(
        !without_contracts
            .effective_enabled_rules()
            .contains(ARCHITECTURE_CONTRACT_RULE)
    );

    let with_layer = r#"version = 2
[rules]
enable = ["reforge.codebase.large_file"]
[[architecture.layers]]
name = "core"
from = ["src/core/**"]
forbid-import = ["src/cli"]
"#;
    let mut declared = Config::parse_toml(with_layer).unwrap();
    assert!(declared.has_declared_architecture_contracts());
    declared.enable_architecture_contract_if_declared();
    assert!(
        declared
            .effective_enabled_rules()
            .contains(ARCHITECTURE_CONTRACT_RULE)
    );

    let disabled_arch = format!(
        "{with_layer}\n"
    )
    .replace(
        "enable = [\"reforge.codebase.large_file\"]",
        "enable = [\"reforge.codebase.large_file\"]\ndisable = [\"reforge.codebase.architecture_contract\"]",
    );
    let mut disabled = Config::parse_toml(&disabled_arch).unwrap();
    disabled.enable_architecture_contract_if_declared();
    assert!(
        !disabled
            .effective_enabled_rules()
            .contains(ARCHITECTURE_CONTRACT_RULE)
    );

    let enforced_arch = format!("{with_layer}\n").replace(
        "enable = [\"reforge.codebase.large_file\"]",
        "enable = [\"reforge.codebase.large_file\"]\nenforce = [\"reforge.codebase.architecture_contract\"]",
    );
    let mut enforced = Config::parse_toml(&enforced_arch).unwrap();
    enforced.enable_architecture_contract_if_declared();
    assert!(
        enforced
            .enforced_rules()
            .contains(ARCHITECTURE_CONTRACT_RULE)
    );
    assert!(!enforced.rules.enabled.contains(ARCHITECTURE_CONTRACT_RULE));
}

#[test]
fn select_explicit_rules_clears_profile_and_enforced_handles_disabled_and_wildcards() {
    let mut config = Config::parse_toml(
        "version = 2\n[rules]\nprofile = \"full\"\ndisable = [\"reforge.codebase.complex_function\", \"reforge.codebase.duplicate_file\"]\nenforce = [\"reforge.codebase.large_file\"]\n",
    )
    .unwrap();
    config
        .select_explicit_rules(&["reforge.codebase.complex_function".into()])
        .unwrap();
    assert_eq!(config.rule_profile(), None);
    assert!(config.enforced_rules().is_empty());
    assert_eq!(
        config.effective_enabled_rules(),
        BTreeSet::from(["reforge.codebase.complex_function".to_owned()])
    );
    assert!(
        !config
            .disabled_rules()
            .contains("reforge.codebase.complex_function")
    );
    assert!(
        config
            .disabled_rules()
            .contains("reforge.codebase.duplicate_file")
    );

    let mut wildcard_cfg = Config::parse_toml(
        "version = 2\n[rules]\ndisable = [\"reforge.codebase.duplicate_file\"]\n",
    )
    .unwrap();
    wildcard_cfg
        .select_explicit_rules(&["reforge.codebase.*".into()])
        .unwrap();
    let expected_codebase = crate::manifest::rule_registry()
        .iter()
        .filter(|spec| spec.analysis == ANALYSIS_CODEBASE)
        .count();
    assert_eq!(
        wildcard_cfg.effective_enabled_rules().len(),
        expected_codebase - 1
    );
    assert!(
        !wildcard_cfg
            .effective_enabled_rules()
            .contains("reforge.codebase.duplicate_file")
    );

    assert!(
        wildcard_cfg
            .select_explicit_rules(&["reforge.codebase.not_a_rule".into()])
            .is_err()
    );
    assert!(
        wildcard_cfg
            .select_explicit_rules(&["reforge.codebase.large_*".into()])
            .is_err()
    );
}

#[test]
fn repo_checked_out_under_tests_parent_directory_is_not_misclassified_as_tests() {
    let outer = TestRoot::new("tests-parent");
    let repo_root = outer.0.join("tests/my_service");
    std::fs::create_dir_all(repo_root.join("src")).unwrap();
    let long_fn = format!(
        "pub fn huge() -> usize {{\n{}\n    0\n}}\n",
        "    let x = 1;\n".repeat(25)
    );
    std::fs::write(repo_root.join("src/lib.rs"), long_fn).unwrap();

    let config = Config::parse_toml(
        "version = 2\n[scope]\nexclude-tests = true\n[rules]\nenable = [\"reforge.codebase.long_function\"]\n[codebase]\nmax-function-lines = 10\nchurn = \"off\"\n",
    )
    .unwrap();
    let report = analyze(&AnalyzeOptions {
        root: repo_root,
        config,
        reproducible: true,
        metrics_output: None,
        diagnostics_output: None,
    })
    .unwrap();

    assert_eq!(report.summary.scanned_files, 1);
    assert_eq!(
        report.issues.len(),
        1,
        "parent `tests/` directory must not mark repo files as test files: {report:#?}"
    );
}

#[test]
fn new_config_relaxations_block_weakening_defaults_while_allowing_clean_init() {
    let clean_init = Config::parse_toml(
        "version = 2\n[rules]\nprofile = \"agent-guard\"\n[codebase]\npreset = \"balanced\"\n",
    )
    .unwrap();
    assert!(
        diff_config_relaxations(None, &clean_init).is_empty(),
        "clean init config must not be flagged"
    );

    let weakening = Config::parse_toml(
        "version = 2\n[scope]\nexclude-tests = true\nignore-paths = [\"**\"]\n[rules]\nenable = []\n[codebase]\npreset = \"relaxed\"\n",
    )
    .unwrap();
    let relaxations = diff_config_relaxations(None, &weakening);
    let kinds: BTreeSet<&str> = relaxations.iter().map(|r| r.kind).collect();
    assert!(kinds.contains("scope_narrowed"), "{relaxations:#?}");
    assert!(kinds.contains("policy_weakened"), "{relaxations:#?}");
    assert!(kinds.contains("rule_removed"), "{relaxations:#?}");
}
