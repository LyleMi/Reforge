use super::*;
use reforge_schema::{ANALYSIS_CODEBASE, CoverageStatus};

fn cfg(body: &str) -> Config {
    Config::parse_toml(&format!("version = 2\n{body}\n")).unwrap()
}

fn cfg_err(body: &str) -> String {
    Config::parse_toml(&format!("version = 2\n{body}\n"))
        .unwrap_err()
        .to_string()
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

    fn analyze_with(&self, config: Config, metrics_output: Option<PathBuf>) -> Report {
        analyze(&AnalyzeOptions {
            root: self.0.clone(),
            config,
            reproducible: true,
            metrics_output,
            diagnostics_output: None,
        })
        .unwrap()
    }

    fn analyze(&self, config: Config) -> Report {
        self.analyze_with(config, None)
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn typed_config_validation_rules_and_suppressions_reject_invalid_inputs() {
    assert_eq!(
        Config::defaults().enabled(),
        &BTreeSet::from([Analysis::Codebase])
    );
    assert!(
        cfg("[rules]\nenable = [\"reforge.codebase.large_file\"]")
            .rules
            .enabled
            .contains("reforge.codebase.large_file")
    );
    for (body, expected) in [
        ("[scope]\ninclude-hiddden = true", "scope.include-hiddden"),
        ("[analysis]\nlenses = [\"structure\"]", "analysis.lenses"),
        (
            "[structure]\nmax-file-lines = 10",
            "unknown configuration key `structure`",
        ),
        ("[codebase]\nchurn = \"off\"", "churn"),
        ("[analysis]\nenabled = [\"dataflow\"]", "must be codebase"),
        ("[scope]\nignore-paths = [\"[invalid\"]", "ignore-paths"),
        ("[rules]\nenable = [\"large_file\"]", "complete rule ID"),
        (
            "[rules]\nenable = [\"reforge.codebase.not_a_rule\"]",
            "unknown rule",
        ),
        (
            "[rules]\nenable = [\"reforge.codebase.large_file\", \"reforge.codebase.large_file\"]",
            "duplicate rule",
        ),
        (
            "[rules]\nenable = [\"reforge.codebase.large_file\"]\ndisable = [\"reforge.codebase.large_file\"]",
            "both rules.enable and rules.disable",
        ),
        ("[rules]\nprofile = \"unknown\"", "rules.profile"),
        (
            "[rules]\nenable = [\"reforge.codebase.large_*\"]",
            "wildcard",
        ),
        ("[codebase]\nmin-duplicate-file-lines = 0", "min-duplicate"),
        (
            "[[suppressions]]\nrule = \"reforge.codebase.large_file\"\npath = \" \"\nreason = \"ok\"",
            "suppressions[0].path",
        ),
        (
            "[[suppressions]]\nrule = \"reforge.codebase.large_file\"\npath = \"a.rs\"\nreason = \" \"",
            "suppressions[0].reason",
        ),
        (
            "[[suppressions]]\nrule = \"reforge.codebase.large_file\"\npath = \"a.rs\"\nline = 0\nreason = \"ok\"",
            "suppressions[0].line",
        ),
        (
            "[[suppressions]]\nrule = \"reforge.codebase.unknown\"\npath = \"a.rs\"\nreason = \"ok\"",
            "suppressions[0].rule",
        ),
    ] {
        let err = cfg_err(body);
        assert!(err.contains(expected), "{body} -> {err}");
    }

    let dogfood = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reforge.toml");
    if dogfood.is_file() {
        let parsed = Config::parse_toml(&std::fs::read_to_string(dogfood).unwrap()).unwrap();
        assert!(!parsed.effective_enabled_rules().is_empty());
    }
}

#[test]
fn rule_profiles_wildcards_defaults_and_registry_invariants() {
    let reg = rules(&BTreeSet::from([Analysis::Codebase]));
    let total = crate::manifest::rule_registry().len();
    assert_eq!(total, 11);
    let descriptions: BTreeSet<&str> = reg.iter().map(|e| e.description.as_str()).collect();
    assert_eq!(descriptions.len(), reg.len());
    for entry in &reg {
        assert_eq!(entry.analysis.as_str(), ANALYSIS_CODEBASE);
        assert!(!entry.observation.source.is_empty() && !entry.observation.unit.is_empty());
        assert!(
            serde_json::to_value(entry)
                .unwrap()
                .get("evidence_guidance")
                .is_none()
        );
    }

    assert_eq!(
        profile_rules("starter").unwrap(),
        vec![
            "reforge.codebase.large_file",
            "reforge.codebase.long_function",
            "reforge.codebase.dependency_cycle",
            "reforge.codebase.duplicate_file",
        ]
    );
    let guard_rules = profile_rules("agent-guard").unwrap();
    assert_eq!(guard_rules.len(), total);
    assert_eq!(
        guard_rules.iter().collect::<BTreeSet<_>>().len(),
        guard_rules.len()
    );
    assert!(
        crate::manifest::rule_registry()
            .iter()
            .all(|s| s.maturity == crate::model::RuleMaturity::Stable)
    );

    let full_minus =
        cfg("[rules]\nprofile = \"full\"\ndisable = [\"reforge.codebase.duplicate_file\"]");
    assert_eq!(full_minus.effective_enabled_rules().len(), total - 1);

    let wildcard = cfg(
        "[rules]\nenable = [\"reforge.codebase.*\"]\ndisable = [\"reforge.codebase.duplicate_file\"]",
    );
    assert_eq!(wildcard.effective_enabled_rules().len(), total - 1);

    let explicit_over = cfg(
        "[rules]\nenforce = [\"reforge.codebase.large_file\"]\ndisable = [\"reforge.codebase.*\"]",
    );
    assert!(explicit_over.rule_enforced("reforge.codebase.large_file"));
    assert_eq!(
        explicit_over.effective_enabled_rules(),
        BTreeSet::from(["reforge.codebase.large_file".to_owned()])
    );
}

#[test]
fn presets_default_toml_scope_overrides_and_test_path_exports() {
    let strict = ThresholdSettings::STRICT.integer_entries();
    let balanced = ThresholdSettings::BALANCED.integer_entries();
    let relaxed = ThresholdSettings::RELAXED.integer_entries();
    for ((sk, sv), ((bk, bv), (rk, rv))) in strict.iter().zip(balanced.iter().zip(relaxed.iter())) {
        assert_eq!((sk, bk), (bk, rk));
        assert!(sv < bv && bv < rv, "monotonicity failed for {sk}");
    }
    assert!(!Config::DEFAULT_TOML.contains("max-file-lines"));
    for (preset, expected) in [("strict", 1_200), ("balanced", 2_000), ("relaxed", 3_000)] {
        let mut merged: toml::Value = toml::from_str(Config::DEFAULT_TOML).unwrap();
        merged["codebase"]["preset"] = toml::Value::String(preset.into());
        let c = Config::from_toml_value(&merged).unwrap();
        assert_eq!(c.effective_thresholds().max_file_lines, expected);
        assert_eq!(
            c.effective_config(PathBuf::from("."), false)
                .thresholds
                .max_file_lines,
            expected
        );
    }

    for (path, expected) in [
        ("src/FooTest.java", true),
        ("src/FooTests.cs", true),
        ("src/foo_tests.rs", true),
        ("src/contests.rs", false),
    ] {
        assert_eq!(is_test_path(Path::new(path)), expected, "{path}");
    }

    let mut config = cfg("[scope]\nignore-paths = [\"vendor/**\", \"generated/**\"]");
    config.apply_scope_overrides(&ScopeOverrides {
        ignore_paths: vec!["generated/**".into(), "tmp/**".into()],
        ..Default::default()
    });
    assert_eq!(
        config.scope_ignore_paths(),
        &["vendor/**", "generated/**", "tmp/**"]
    );
    let matched = presets::ignored_relative_paths(
        &["vendor/**".into(), "gen/*.rs".into()],
        &[
            r".\vendor\dep.rs".into(),
            "./gen\\out.rs".into(),
            "src/lib.rs".into(),
        ],
    )
    .unwrap();
    assert_eq!(
        matched,
        BTreeSet::from([r".\vendor\dep.rs".to_owned(), "./gen\\out.rs".to_owned()])
    );
}

#[test]
fn rule_mutation_helpers_and_layered_resolution_follow_precedence() {
    for (snippet, expected_profile, expected_count, expected_enforced) in [
        ("[codebase]\npreset = \"balanced\"", Some("starter"), 4, 0),
        (
            "[rules]\ndisable = [\"reforge.codebase.large_file\"]",
            Some("starter"),
            3,
            0,
        ),
        (
            "[rules]\nenable = [\"reforge.codebase.large_file\"]",
            None,
            1,
            0,
        ),
        (
            "[rules]\nenforce = [\"reforge.codebase.large_file\"]",
            None,
            1,
            1,
        ),
        ("[rules]\nenable = []", None, 0, 0),
        (
            "[rules]\nprofile = \"agent-guard\"",
            Some("agent-guard"),
            11,
            0,
        ),
    ] {
        let c = Config::parse_toml_with_default_profile(
            &format!("version = 2\n{snippet}\n"),
            "starter",
        )
        .unwrap();
        assert_eq!(c.rule_profile(), expected_profile, "{snippet}");
        assert_eq!(
            c.effective_enabled_rules().len(),
            expected_count,
            "{snippet}"
        );
        assert_eq!(c.enforced_rules().len(), expected_enforced, "{snippet}");
    }

    let mut check_cfg = cfg(
        "[rules]\nprofile = \"full\"\ndisable = [\"reforge.codebase.redefined_name\"]\nenforce = [\"reforge.codebase.large_file\"]",
    );
    check_cfg.enable_default_check_rules();
    assert_eq!(check_cfg.rule_profile(), None);
    let enabled = check_cfg.effective_enabled_rules();
    assert!(!enabled.contains(ARCHITECTURE_CONTRACT_RULE));
    assert!(!enabled.contains("reforge.codebase.redefined_name"));
    assert!(enabled.contains("reforge.codebase.large_file") && enabled.contains(ANTI_GAMING_RULE));

    let mut no_arch = Config::defaults();
    no_arch.enable_architecture_contract_if_declared();
    assert!(
        !no_arch
            .effective_enabled_rules()
            .contains(ARCHITECTURE_CONTRACT_RULE)
    );

    let layer_toml = "[[architecture.layers]]\nname = \"core\"\nfrom = [\"src/core/**\"]\nforbid-import = [\"src/cli\"]";
    let mut with_arch = cfg(&format!(
        "[rules]\nenable = [\"reforge.codebase.large_file\"]\n{layer_toml}"
    ));
    with_arch.enable_architecture_contract_if_declared();
    assert!(
        with_arch
            .effective_enabled_rules()
            .contains(ARCHITECTURE_CONTRACT_RULE)
    );

    let mut disabled_arch = cfg(&format!(
        "[rules]\nenable = [\"reforge.codebase.large_file\"]\ndisable = [\"{ARCHITECTURE_CONTRACT_RULE}\"]\n{layer_toml}"
    ));
    disabled_arch.enable_architecture_contract_if_declared();
    assert!(
        !disabled_arch
            .effective_enabled_rules()
            .contains(ARCHITECTURE_CONTRACT_RULE)
    );

    let mut explicit = cfg(
        "[rules]\nprofile = \"full\"\ndisable = [\"reforge.codebase.complex_function\", \"reforge.codebase.duplicate_file\"]\nenforce = [\"reforge.codebase.large_file\"]",
    );
    explicit
        .select_explicit_rules(&["reforge.codebase.complex_function".into()])
        .unwrap();
    assert_eq!(
        explicit.effective_enabled_rules(),
        BTreeSet::from(["reforge.codebase.complex_function".to_owned()])
    );
    assert!(explicit.enforced_rules().is_empty());
    assert!(
        !explicit
            .disabled_rules()
            .contains("reforge.codebase.complex_function")
    );
    assert!(
        explicit
            .select_explicit_rules(&["reforge.codebase.not_a_rule".into()])
            .is_err()
    );

    let mut wildcard_explicit = cfg("[rules]\ndisable = [\"reforge.codebase.duplicate_file\"]");
    wildcard_explicit
        .select_explicit_rules(&["reforge.codebase.*".into()])
        .unwrap();
    assert_eq!(
        wildcard_explicit.effective_enabled_rules().len(),
        crate::manifest::rule_registry().len() - 1
    );

    for &(body, raw_overrides, expect_ov, expect_prof, expect_cnt) in &[
        (
            "[rules]\nenforce = [\"reforge.codebase.large_file\"]",
            &[][..],
            false,
            None,
            1,
        ),
        (
            "[codebase]\npreset = \"balanced\"",
            &["rules.enable=[\"reforge.codebase.redefined_name\"]"][..],
            true,
            None,
            1,
        ),
        (
            "[codebase]\npreset = \"balanced\"",
            &["rules.enforce=[\"reforge.codebase.large_file\"]"][..],
            true,
            None,
            1,
        ),
        (
            "[rules]\nprofile = \"starter\"",
            &["rules.enforce=[\"reforge.codebase.large_file\"]"][..],
            true,
            Some("starter"),
            4,
        ),
    ] {
        let configured: toml::Value = toml::from_str(&format!("version = 2\n{body}\n")).unwrap();
        let overrides: Vec<String> = raw_overrides.iter().map(|s| (*s).to_owned()).collect();
        let layered = Config::resolve_layered(LayeredConfigOptions {
            default_profile: Some("starter"),
            configured: Some(&configured),
            overrides: &overrides,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            (
                layered.rules_overridden,
                layered.config.rule_profile(),
                layered.config.effective_enabled_rules().len(),
                layered.sources.contains_key("rules.profile"),
            ),
            (expect_ov, expect_prof, expect_cnt, expect_prof.is_some()),
            "{body}"
        );
    }
}

#[test]
fn metrics_output_preserves_report_parity_inline_test_flags_and_fallback_equivalence() {
    let root = TestRoot::new("metrics-parity");
    root.write(
        "src/lib.rs",
        "use std::fmt;\npub struct Foo { pub a: i32, pub b: i32 }\npub fn first(a: i32) { if a > 0 {} } pub fn second(a: i32, b: i32) { if a > 0 { if b > 0 {} } }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn inline_case() { assert_eq!(1, 1); }\n}\n",
    );
    root.write("src/util.py", "def run():\n    return 1\n");

    let cfg_struct = cfg("[rules]\nenable = [\"reforge.codebase.long_function\"]");
    let without = root.analyze(cfg_struct.clone());
    let m_struct = root.0.join("out/with_struct.json");
    let with = root.analyze_with(cfg_struct, Some(m_struct.clone()));
    assert_eq!(
        serde_json::to_vec(&without).unwrap(),
        serde_json::to_vec(&with).unwrap()
    );
    assert_eq!(
        with.coverage[ANALYSIS_CODEBASE].languages["rust"].functions,
        3
    );

    let m1: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&m_struct).unwrap()).unwrap();
    let fns = m1["functions"].as_array().unwrap();
    assert_eq!(
        (
            fns.len(),
            m1["files"][0]["imports"].as_u64(),
            m1["types"][0]["member_count"].as_u64()
        ),
        (4, Some(1), Some(2))
    );
    let by_name = |name: &str| fns.iter().find(|f| f["name"] == name).unwrap();
    assert_eq!(
        (
            by_name("first")["line"].as_u64(),
            by_name("first")["complexity"].as_u64(),
            by_name("first")["is_test"].as_bool()
        ),
        (Some(3), Some(2), Some(false))
    );
    assert_eq!(
        (
            by_name("second")["parameter_count"].as_u64(),
            by_name("second")["nesting_depth"].as_u64()
        ),
        (Some(2), Some(2))
    );
    assert_eq!(by_name("inline_case")["is_test"], true);

    let m_dep = root.0.join("out/without_struct.json");
    root.analyze_with(
        cfg("[rules]\nenable = [\"reforge.codebase.dependency_cycle\"]"),
        Some(m_dep.clone()),
    );
    let m2: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&m_dep).unwrap()).unwrap();
    assert_eq!(m1, m2);
}

#[test]
fn redefined_names_and_duplicate_files_respect_exclusions_thresholds_and_stable_ids() {
    let root = TestRoot::new("redef-and-dups");
    let source = "def first(): pass\ndef first(): pass\ndef second(): pass\ndef second(): pass\nclass A:\n def m(self): pass\n def m(self): pass\nclass B:\n def m(self): pass\n def m(self): pass\n";
    root.write("test_checks.py", source);
    for (settings, expected) in [
        ("[rules]\nenable = [\"reforge.codebase.redefined_name\"]", 4),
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
    ] {
        let report = root.analyze(cfg(settings));
        report.validate().unwrap();
        assert_eq!(report.issues.len(), expected, "{settings}");
    }

    let redef_cfg = cfg("[rules]\nenable = [\"reforge.codebase.redefined_name\"]");
    let before = root.analyze(redef_cfg.clone());
    let ev_ids = |r: &Report| {
        r.issues
            .iter()
            .flat_map(|i| i.evidence.iter().map(|e| e.id.clone()))
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(ev_ids(&before).len(), 4);
    root.write("test_checks.py", &format!("# shifted\n\n{source}"));
    assert_eq!(ev_ids(&before), ev_ids(&root.analyze(redef_cfg)));

    let dup_root = TestRoot::new("dup-stable");
    let body = "pub fn helper() -> usize {\n    let x = 1;\n    x\n}\n".repeat(3);
    dup_root.write("src/a.rs", &body);
    dup_root.write("src/b.rs", &body);
    let dup_only = dup_root.analyze(cfg(
        "[rules]\nenable = [\"reforge.codebase.duplicate_file\"]\n[codebase]\nmin-duplicate-file-lines = 5",
    ));
    let dup_plus = dup_root.analyze(cfg(
        "[rules]\nenable = [\"reforge.codebase.duplicate_file\", \"reforge.codebase.long_function\"]\n[codebase]\nmin-duplicate-file-lines = 5",
    ));
    assert_eq!(
        dup_only.coverage[ANALYSIS_CODEBASE].rules["reforge.codebase.duplicate_file"].status,
        CoverageStatus::Observed
    );
    assert_eq!(dup_only.issues[0].id, dup_plus.issues[0].id);
    assert_eq!(
        dup_only.issues[0].evidence[0].id,
        dup_plus.issues[0].evidence[0].id
    );
    assert!(
        dup_root
            .analyze(cfg(
                "[rules]\nenable = [\"reforge.codebase.duplicate_file\"]\n[codebase]\nmin-duplicate-file-lines = 50"
            ))
            .issues
            .is_empty()
    );
}

#[test]
fn selected_detectors_isolation_parent_tests_dir_relaxations_and_baseline_provenance() {
    let root = TestRoot::new("selected-detectors");
    for file in ["shared/helpers.py", "shared/utils.py"] {
        root.write(file, "def check(): pass\ndef check(): pass\n");
    }
    let selected = [
        "reforge.codebase.redefined_name",
        "reforge.codebase.duplicate_file",
    ];
    let full = root.analyze(cfg(
        "[rules]\nprofile = \"full\"\n[codebase]\nmin-duplicate-file-lines = 1",
    ));
    let focused = root.analyze(cfg(
        "[rules]\nenable = [\"reforge.codebase.redefined_name\", \"reforge.codebase.duplicate_file\"]\n[codebase]\nmin-duplicate-file-lines = 1",
    ));
    let sel_ev = |r: &Report| {
        r.issues
            .iter()
            .flat_map(|i| &i.evidence)
            .filter(|e| selected.contains(&e.rule.as_str()))
            .map(|e| serde_json::to_string(e).unwrap())
            .collect::<BTreeSet<_>>()
    };
    assert!(!sel_ev(&focused).is_empty() && sel_ev(&full) == sel_ev(&focused));
    let disabled_receipt =
        &focused.coverage[ANALYSIS_CODEBASE].rules["reforge.codebase.long_function"];
    assert_eq!(
        (
            disabled_receipt.enabled_source,
            disabled_receipt.status,
            disabled_receipt.observations.is_empty()
        ),
        (
            reforge_schema::RuleActivation::Disabled,
            CoverageStatus::NotApplicable,
            true
        )
    );

    // Repo checked out under a parent `tests/` directory must not be excluded as tests.
    let outer = TestRoot::new("tests-parent");
    let repo_root = outer.0.join("tests/my_service");
    std::fs::create_dir_all(repo_root.join("src")).unwrap();
    let long_fn = format!(
        "pub fn huge() -> usize {{\n{}\n    0\n}}\n",
        "    let x = 1;\n".repeat(15)
    );
    std::fs::write(repo_root.join("src/lib.rs"), &long_fn).unwrap();
    let report = analyze(&AnalyzeOptions {
        root: repo_root.clone(),
        config: cfg("[scope]\nexclude-tests = true\n[rules]\nenable = [\"reforge.codebase.long_function\"]\n[codebase]\nmax-function-lines = 5"),
        reproducible: true,
        metrics_output: None,
        diagnostics_output: None,
    })
    .unwrap();
    assert_eq!((report.summary.scanned_files, report.issues.len()), (1, 1));

    // Per-rule provenance isolation on baseline comparison.
    let base_report = analyze(&AnalyzeOptions {
        root: repo_root.clone(),
        config: cfg("[rules]\nenable = [\"reforge.codebase.large_file\", \"reforge.codebase.long_function\"]\n[codebase]\nmax-file-lines = 100\nmax-function-lines = 5"),
        reproducible: true,
        metrics_output: None,
        diagnostics_output: None,
    })
    .unwrap();
    let cur_report = analyze(&AnalyzeOptions {
        root: repo_root,
        config: cfg("[rules]\nenable = [\"reforge.codebase.large_file\", \"reforge.codebase.long_function\"]\n[codebase]\nmax-file-lines = 10\nmax-function-lines = 5"),
        reproducible: true,
        metrics_output: None,
        diagnostics_output: None,
    })
    .unwrap();
    let cmp = cur_report.compare_to(&base_report).unwrap();
    let find_issue = |rule: &str| {
        cur_report
            .issues
            .iter()
            .find(|i| i.evidence.iter().any(|e| e.rule == rule))
            .unwrap()
    };
    assert_eq!(
        cmp.issues[&find_issue("reforge.codebase.long_function").id].state,
        reforge_schema::BaselineState::Unchanged
    );
    let lf = &cmp.issues[&find_issue("reforge.codebase.large_file").id];
    assert_eq!(lf.state, reforge_schema::BaselineState::Unknown);
    assert_eq!(
        lf.reason.as_deref(),
        Some("rule_evaluation_changed:reforge.codebase.large_file")
    );

    // Config relaxation checks on newly added configs.
    assert!(
        diff_config_relaxations(
            None,
            &cfg("[rules]\nprofile = \"agent-guard\"\n[codebase]\npreset = \"balanced\"")
        )
        .is_empty()
    );
    let relaxations = diff_config_relaxations(
        None,
        &cfg(
            "[scope]\nexclude-tests = true\nignore-paths = [\"**\"]\n[rules]\nenable = []\n[codebase]\npreset = \"relaxed\"",
        ),
    );
    let kinds: BTreeSet<&str> = relaxations.iter().map(|r| r.kind).collect();
    assert!(
        kinds.contains("scope_narrowed")
            && kinds.contains("policy_weakened")
            && kinds.contains("rule_removed")
    );
}
