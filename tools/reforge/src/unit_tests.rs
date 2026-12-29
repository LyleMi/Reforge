use super::*;

fn test_provenance(
    coverage: &BTreeMap<String, reforge_schema::AnalysisCoverage>,
    issues: &[reforge_schema::Issue],
) -> reforge_schema::ReportProvenance {
    let analyses = coverage
        .keys()
        .map(|analysis| {
            (
                analysis.clone(),
                reforge_schema::AnalysisProvenance {
                    config_digest: format!("cfg7-{analysis}"),
                    policy_digest: format!("pol7-{analysis}"),
                },
            )
        })
        .collect();
    let rules = issues
        .iter()
        .flat_map(|issue| issue.evidence.iter().map(|ev| ev.rule.clone()))
        .map(|rule| {
            (
                rule.clone(),
                reforge_schema::RuleProvenance {
                    semantic_version: "1.0.0".into(),
                    evaluation_digest: format!("eval7-{rule}"),
                },
            )
        })
        .collect();
    reforge_schema::ReportProvenance {
        identity_scheme: reforge_schema::IDENTITY_SCHEME.into(),
        scope_digest: "scope7-test".into(),
        analyses,
        rules,
    }
}

fn gate_report(kind: reforge_schema::IssueKind) -> Report {
    let issue = reforge_schema::Issue::new(reforge_schema::IssueInput {
        kind,
        analysis: "codebase".into(),
        family: "reforge.codebase.file_size".into(),
        subject: reforge_schema::Subject::File {
            entity: reforge_schema::EntityRef::new("file:src/lib.rs", "src/lib.rs", None),
        },
        title: "Large file".into(),
        guidance: "Split cohesive responsibilities.".into(),
        evidence: vec![reforge_schema::Evidence::new(
            "reforge.codebase.large_file",
            "file:src/lib.rs",
            "large file",
        )],
    });
    let coverage = BTreeMap::from([(
        "codebase".into(),
        reforge_schema::AnalysisCoverage {
            status: reforge_schema::CoverageStatus::Observed,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules: BTreeMap::new(),
            limitations: Vec::new(),
        },
    )]);
    let issues = vec![issue];
    let provenance = test_provenance(&coverage, &issues);
    Report::new(reforge_schema::ReportInput {
        producer: reforge_schema::Producer {
            name: "reforge.analyze".into(),
            version: "test".into(),
            revision: None,
        },
        target: reforge_schema::Target {
            root: "/work".into(),
            workspace_identity: "rw5-test".into(),
            source_revision: None,
        },
        provenance,
        suppression: reforge_schema::SuppressionSummary::default(),
        coverage,
        issues,
    })
}

#[test]
fn gates_count_only_policy_and_fail_closed_for_unknown() {
    let advisory = gate_report(reforge_schema::IssueKind::Advisory);
    assert_eq!(gate_failures(&advisory, Some(GateArg::All)).unwrap(), 0);

    let mut policy = gate_report(reforge_schema::IssueKind::Policy);
    assert_eq!(gate_failures(&policy, Some(GateArg::All)).unwrap(), 1);
    let id = policy.issues[0].id.clone();
    for (state, expected) in [
        (reforge_schema::BaselineState::New, 1),
        (reforge_schema::BaselineState::Updated, 1),
        (reforge_schema::BaselineState::Unknown, 1),
        (reforge_schema::BaselineState::Unchanged, 0),
        (reforge_schema::BaselineState::Absent, 0),
    ] {
        policy.baseline_comparison = Some(reforge_schema::BaselineComparison {
            issues: BTreeMap::from([(
                id.clone(),
                reforge_schema::BaselineEntry {
                    state,
                    reason: None,
                },
            )]),
        });
        assert_eq!(
            gate_failures(&policy, Some(GateArg::New)).unwrap(),
            expected,
            "{state:?}"
        );
    }

    policy.issues.clear();
    policy.baseline_comparison = Some(reforge_schema::BaselineComparison {
        issues: BTreeMap::from([(
            id,
            reforge_schema::BaselineEntry {
                state: reforge_schema::BaselineState::Unknown,
                reason: Some("policy_issue:coverage_changed".into()),
            },
        )]),
    });
    assert_eq!(gate_failures(&policy, Some(GateArg::New)).unwrap(), 1);
}

fn monorepo_workspace_root() -> Option<PathBuf> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent()?.parent()?;
    (root.join("tools/reforge") == manifest_dir
        && root.join("Cargo.toml").is_file()
        && root.join("AGENTS.md").is_file())
    .then(|| root.to_path_buf())
}

fn read_workspace_file(root: &Path, rel: &str) -> String {
    let path = root.join(rel);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

#[test]
fn repository_guide_uses_current_cli_vocabulary() {
    let Some(root) = monorepo_workspace_root() else {
        return;
    };
    let guide = read_workspace_file(&root, "AGENTS.md");
    assert!(guide.contains("--analysis codebase"));
    assert!(guide.contains("`rules`"));
    for removed in [
        "--analysis structure",
        "`catalog`",
        "`map`",
        "`comments`",
        "extended-comments",
        "web/report-app",
    ] {
        assert!(
            !guide.contains(removed),
            "AGENTS.md must not reference removed feature `{removed}`"
        );
    }
    for rel in [
        "skills/reforge-analyze/SKILL.md",
        ".codex-plugin/plugin.json",
        "scripts/install-agent-workflow.sh",
    ] {
        let content = read_workspace_file(&root, rel);
        for removed in ["reforge map", "reforge comments", "--output html"] {
            assert!(
                !content.contains(removed),
                "{rel} must not reference removed command `{removed}`"
            );
        }
    }
}

#[test]
fn distributed_agent_contracts_use_current_schema_versions() {
    let Some(root) = monorepo_workspace_root() else {
        return;
    };
    let version = env!("CARGO_PKG_VERSION");
    let schema_version = reforge_schema::REPORT_SCHEMA_VERSION;
    let bundle: serde_json::Value =
        serde_json::from_str(&read_workspace_file(&root, ".codex-plugin/bundle.json")).unwrap();
    let plugin: serde_json::Value =
        serde_json::from_str(&read_workspace_file(&root, ".codex-plugin/plugin.json")).unwrap();
    let claude_plugin: serde_json::Value =
        serde_json::from_str(&read_workspace_file(&root, ".claude-plugin/plugin.json")).unwrap();
    let claude_marketplace: serde_json::Value = serde_json::from_str(&read_workspace_file(
        &root,
        ".claude-plugin/marketplace.json",
    ))
    .unwrap();
    let agy_plugin: serde_json::Value = serde_json::from_str(&read_workspace_file(
        &root,
        ".antigravity-plugin/plugin.json",
    ))
    .unwrap();
    let agy_hooks: serde_json::Value =
        serde_json::from_str(&read_workspace_file(&root, "hooks.json")).unwrap();
    let claude_hooks: serde_json::Value =
        serde_json::from_str(&read_workspace_file(&root, "hooks/hooks.json")).unwrap();

    assert_eq!(bundle["cli_version"], version);
    assert_eq!(bundle["binaries"]["reforge"]["version"], version);
    assert_eq!(plugin["version"], version);
    assert_eq!(bundle["report_schema"], schema_version);
    assert_eq!(claude_plugin["name"], "reforge");
    assert_eq!(claude_plugin["version"], version);
    assert_eq!(claude_marketplace["metadata"]["version"], version);
    assert_eq!(claude_marketplace["plugins"][0]["version"], version);
    assert_eq!(claude_marketplace["plugins"][0]["source"], "./");
    assert_eq!(agy_plugin["name"], "reforge");
    assert_eq!(agy_plugin["version"], version);
    let agy_stop = agy_hooks["reforge-check"]["Stop"].as_array().unwrap();
    assert!(!agy_stop.is_empty());
    let claude_stop = claude_hooks["hooks"]["Stop"].as_array().unwrap();
    assert!(!claude_stop.is_empty());

    let expected_tag = format!("v{version}");
    let action_yml = read_workspace_file(&root, "action.yml");
    assert!(
        action_yml.contains(&format!("default: '{expected_tag}'"))
            || action_yml.contains(&format!("default: \"{expected_tag}\""))
            || action_yml.contains(&format!("default: {expected_tag}")),
        "action.yml default version must match {expected_tag}"
    );
    let action_sh = read_workspace_file(&root, "scripts/action-run.sh");
    assert!(
        action_sh.contains(&format!("\"{expected_tag}\""))
            || action_sh.contains(&format!("'{expected_tag}'"))
            || action_sh.contains(&format!(":-{expected_tag}")),
        "scripts/action-run.sh fallback version must match {expected_tag}"
    );

    let schema_phrase = format!("report schema `{schema_version}`");
    for rel in [
        "skills/SKILL.template.md",
        "skills/reforge-analyze/SKILL.md",
    ] {
        let contract = read_workspace_file(&root, rel);
        assert!(contract.contains(&schema_phrase), "{rel}");
        if rel != "skills/SKILL.template.md" {
            assert!(
                contract.contains(&format!("CLI `{version}`")),
                "distributed skill {rel} must require CLI {version}"
            );
        }
    }
}

#[test]
fn nested_override_updates_effective_value() {
    let mut value: toml::Value = toml::from_str(default_config()).unwrap();
    apply_override(&mut value, "codebase.max-file-lines=700").unwrap();
    assert_eq!(
        value_at(&value, "codebase.max-file-lines").and_then(toml::Value::as_integer),
        Some(700)
    );
}

#[test]
fn malformed_set_override_fails_cleanly_instead_of_coercing_to_string() {
    let mut value: toml::Value = toml::from_str(default_config()).unwrap();
    for bad in [
        "rules.enable=[unclosed",
        "codebase.preset=\"unterminated",
        "codebase.max-file-lines=12abc",
        "codebase.preset=",
        "scope.ignore-paths=['a', 'b'",
    ] {
        let err = apply_override(&mut value, bad).unwrap_err();
        assert!(
            err.to_string().contains("invalid TOML value")
                || err.to_string().contains("must not be empty"),
            "expected clean TOML error for `{bad}`, got: {err}"
        );
    }
    // Clean bare-word enum values still work ergonomically.
    apply_override(&mut value, "codebase.preset=strict").unwrap();
    assert_eq!(
        value_at(&value, "codebase.preset").and_then(toml::Value::as_str),
        Some("strict")
    );
}

#[test]
fn config_show_materializes_all_preset_threshold_sources() {
    let mut value: toml::Value = toml::from_str(default_config()).unwrap();
    apply_override(&mut value, "codebase.preset='strict'").unwrap();
    let mut sources = effective_sources(&value, None, None);
    sources.insert("codebase.preset".into(), "cli --set".into());
    materialize_preset_thresholds(&mut value, &mut sources).unwrap();
    for (key, expected) in [
        ("codebase.max-file-lines", 1_200),
        ("codebase.max-function-lines", 150),
        ("codebase.max-function-complexity", 25),
        ("codebase.max-nesting-depth", 6),
        ("codebase.max-type-lines", 400),
        ("codebase.max-type-members", 50),
    ] {
        assert_eq!(
            value_at(&value, key).and_then(toml::Value::as_integer),
            Some(expected),
            "{key}"
        );
        assert_eq!(
            sources.get(key).map(String::as_str),
            Some("strict preset (cli --set)"),
            "{key}"
        );
    }
}

#[test]
fn clap_errors_stay_typed_with_exit_code_two_and_no_anyhow_wrapping() {
    let err = run_from(["reforge", "analyze", "--unknown-flag"]).unwrap_err();
    assert!(matches!(err, CliError::Clap(_)));
    assert_eq!(err.exit_code(), ExitCode::from(2));

    let missing_baseline = run_from(["reforge", "analyze", ".", "--gate", "new"]).unwrap_err();
    assert!(matches!(missing_baseline, CliError::Clap(_)));
    assert_eq!(missing_baseline.exit_code(), ExitCode::from(2));

    let missing_gate = run_from([
        "reforge",
        "analyze",
        ".",
        "--gate-rule",
        "reforge.codebase.large_file",
    ])
    .unwrap_err();
    assert!(matches!(missing_gate, CliError::Clap(_)));
    assert_eq!(missing_gate.exit_code(), ExitCode::from(2));
}

#[test]
fn config_uses_analysis_enabled_and_rejects_removed_lenses() {
    let defaults: toml::Value = toml::from_str(default_config()).unwrap();
    assert_eq!(
        value_at(&defaults, "analysis.enabled")
            .and_then(toml::Value::as_array)
            .map(Vec::len),
        Some(1)
    );
    let removed: toml::Value =
        toml::from_str("version = 2\n[analysis]\nlenses = ['codebase']\n").unwrap();
    let error = validate_config(&removed).unwrap_err().to_string();
    assert_eq!(
        error,
        "`analysis.lenses` was removed; use `analysis.enabled`"
    );
}

#[test]
fn cli_defaults_enable_a_deterministic_stable_starter_set() {
    let defaults: toml::Value = toml::from_str(default_config()).unwrap();
    assert_eq!(
        value_at(&defaults, "rules.profile").and_then(toml::Value::as_str),
        Some("starter")
    );
    let enabled = Config::from_toml_value(&defaults)
        .unwrap()
        .effective_enabled_rules();

    assert_eq!(
        enabled,
        BTreeSet::from([
            "reforge.codebase.large_file".to_owned(),
            "reforge.codebase.long_function".to_owned(),
            "reforge.codebase.dependency_cycle".to_owned(),
            "reforge.codebase.duplicate_file".to_owned(),
        ])
    );
}

#[test]
fn load_config_allows_profile_disable_and_enforce_without_default_enable_conflict() {
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "reforge-cfg-merge-{}-{suffix}",
        std::process::id()
    ));
    std::fs::create_dir_all(dir.join(".git")).unwrap();

    for (name, toml_text, expected_enabled, expected_enforced) in [
        (
            "profile_plus_disable",
            "version = 2\n[rules]\nprofile = \"starter\"\ndisable = [\"reforge.codebase.large_file\"]\n",
            3usize,
            0usize,
        ),
        (
            "enforce_starter_rule",
            "version = 2\n[rules]\nenforce = [\"reforge.codebase.large_file\"]\n",
            4usize,
            1usize,
        ),
        (
            "disable_starter_rule",
            "version = 2\n[rules]\ndisable = [\"reforge.codebase.duplicate_file\"]\n",
            3usize,
            0usize,
        ),
        (
            "explicit_enable_replaces_starter",
            "version = 2\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]\n",
            1usize,
            0usize,
        ),
    ] {
        std::fs::write(dir.join("reforge.toml"), toml_text).unwrap();
        let (_, merged) = load_config(None, &dir).unwrap();
        let cfg = Config::from_toml_value(&merged)
            .unwrap_or_else(|err| panic!("{name} must load cleanly: {err}"));
        assert_eq!(cfg.effective_enabled_rules().len(), expected_enabled, "{name}");
        assert_eq!(cfg.enforced_rules().len(), expected_enforced, "{name}");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gate_failures_fails_closed_when_policy_issue_missing_from_comparison() {
    let mut policy = gate_report(reforge_schema::IssueKind::Policy);
    policy.baseline_comparison = Some(reforge_schema::BaselineComparison {
        issues: BTreeMap::new(),
    });
    assert_eq!(gate_failures(&policy, Some(GateArg::New)).unwrap(), 1);
}

#[test]
fn config_rejects_nested_unknown_keys() {
    let mut value: toml::Value = toml::from_str(default_config()).unwrap();
    apply_override(&mut value, "codebase.max-file-linez=2").unwrap();
    let error = validate_config(&value).unwrap_err().to_string();
    assert!(error.contains("codebase.max-file-linez"));
}

#[test]
fn config_rejects_invalid_nested_types_and_ranges() {
    for (override_value, expected) in [
        ("scope.include-hidden='yes'", "scope.include-hidden"),
        ("scope.ignore-paths=[1]", "scope.ignore-paths"),
        ("codebase.preset='fast'", "codebase.preset"),
        ("codebase.max-file-lines=0", "codebase.max-file-lines"),
    ] {
        let mut value: toml::Value = toml::from_str(default_config()).unwrap();
        apply_override(&mut value, override_value).unwrap();
        let error = validate_config(&value).unwrap_err().to_string();
        assert!(error.contains(expected), "{override_value}: {error}");
    }
}

#[test]
fn config_rejects_unknown_suppression_rules_with_location() {
    let value: toml::Value = toml::from_str(
        r#"version = 2
[[suppressions]]
rule = "reforge.codebase.not_a_rule"
path = "src/**"
reason = "test"
"#,
    )
    .unwrap();
    let error = validate_config(&value).unwrap_err().to_string();
    assert!(error.contains("suppressions[0].rule"));
    assert!(error.contains("reforge.codebase.not_a_rule"));
}

#[test]
fn discovered_config_overlays_built_in_defaults() {
    let mut defaults: toml::Value = toml::from_str(default_config()).unwrap();
    let configured: toml::Value =
        toml::from_str("version = 2\n[codebase]\nmin-duplicate-file-lines = 30\n").unwrap();
    merge_config(&mut defaults, configured.clone());
    assert_eq!(
        value_at(&defaults, "codebase.min-duplicate-file-lines").and_then(toml::Value::as_integer),
        Some(30)
    );
    assert_eq!(
        value_at(&defaults, "codebase.preset").and_then(toml::Value::as_str),
        Some("balanced")
    );
    assert_eq!(value_at(&defaults, "codebase.max-file-lines"), None);
    let effective = effective_config_with_preset(&configured).unwrap();
    assert_eq!(
        value_at(&effective, "codebase.max-file-lines").and_then(toml::Value::as_integer),
        Some(2_000)
    );
}

#[test]
fn removed_mode_and_packs_are_rejected() {
    for input in [
        "version = 2\n[dataflow.search]\nmax-path-steps = 24\n",
        "version = 2\n[packs.unity]\nmode = 'on'\n",
    ] {
        let value: toml::Value = toml::from_str(input).unwrap();
        assert!(validate_config(&value).is_err());
    }
}
