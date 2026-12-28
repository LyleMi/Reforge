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
    assert!(!guide.contains("--analysis structure"));
    assert!(!guide.contains("`catalog`"));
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
    let action_ps1 = read_workspace_file(&root, "scripts/action-run.ps1");
    assert!(
        action_ps1.contains(&format!("\"{expected_tag}\""))
            || action_ps1.contains(&format!("'{expected_tag}'")),
        "scripts/action-run.ps1 fallback version must match {expected_tag}"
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
    apply_override(&mut value, "dataflow.search.max-path-steps=24").unwrap();
    assert_eq!(
        value_at(&value, "dataflow.search.max-path-steps").and_then(toml::Value::as_integer),
        Some(24)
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
        ("codebase.max-file-lines", 600),
        ("codebase.max-dir-files", 30),
        ("codebase.min-similar-functions", 2),
        ("codebase.min-function-tokens", 60),
        ("codebase.max-function-lines", 60),
        ("codebase.max-function-complexity", 12),
        ("codebase.max-nesting-depth", 3),
        ("codebase.max-function-parameters", 4),
        ("codebase.max-type-lines", 200),
        ("codebase.max-type-members", 25),
        ("codebase.max-imports", 25),
        ("codebase.max-public-items", 20),
        ("codebase.max-functions-per-file", 35),
        ("codebase.max-functions-per-100-lines", 10),
        ("codebase.max-small-function-ratio", 65),
        ("codebase.min-module-functions", 16),
        ("codebase.min-clustered-function-percent", 40),
        ("codebase.min-repeated-literal-occurrences", 8),
        ("codebase.min-data-clump-occurrences", 3),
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
    assert_eq!(
        value_at(&value, "codebase.function-similarity").and_then(toml::Value::as_float),
        Some(0.80)
    );
    assert_eq!(
        sources
            .get("codebase.function-similarity")
            .map(String::as_str),
        Some("strict preset (cli --set)")
    );
}

#[test]
fn baseline_identity_includes_selected_analyses() {
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "reforge-baseline-identity-{}-{suffix}",
        std::process::id()
    ));
    std::fs::create_dir_all(root.join("src/application")).unwrap();
    std::fs::create_dir_all(root.join("src/adapters")).unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        "pub mod application;\npub mod transport;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/transport.rs"),
        "pub fn send(payload: String) { drop(payload); }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/application/mod.rs"),
        "pub fn handle(req: String) { crate::transport::send(req); }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/dup.py"),
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    )
    .unwrap();

    let run = |analyses: &[Analysis]| -> Report {
        let raw: toml::Value = toml::from_str(
            r#"version = 2
[rules]
enable = ["reforge.codebase.redefined_name", "reforge.dataflow.adapter_flow_bypass"]
[codebase]
churn = "off"
[[dataflow.policies]]
name = "http-client"
language = "rust"
protected-paths = ["src/application/**"]
adapter-paths = ["src/adapters/**"]
[[dataflow.policies.sinks]]
path = "src/transport.rs"
symbol = "crate::transport::send"
"#,
        )
        .unwrap();
        let mut defaults: toml::Value = toml::from_str(default_config()).unwrap();
        merge_config(&mut defaults, raw);
        let mut config = Config::parse_toml(&toml::to_string(&defaults).unwrap()).unwrap();
        config
            .set_enabled(analyses.iter().copied().collect())
            .unwrap();
        api::analyze(&AnalyzeOptions {
            root: root.clone(),
            config,
            reproducible: true,
            metrics_output: None,
            flow_ir_output: None,
            diagnostics_output: None,
        })
        .unwrap()
    };

    let codebase_only = run(&[Analysis::Codebase]);
    let dataflow_only = run(&[Analysis::Dataflow]);
    let combined = run(&[Analysis::Codebase, Analysis::Dataflow]);
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(
        codebase_only
            .provenance
            .analyses
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        vec!["codebase"]
    );
    assert_eq!(
        dataflow_only
            .provenance
            .analyses
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        vec!["dataflow"]
    );
    assert_eq!(
        combined
            .provenance
            .analyses
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        vec!["codebase", "dataflow"]
    );
    assert_ne!(codebase_only.provenance, dataflow_only.provenance);
    assert_ne!(codebase_only.provenance, combined.provenance);

    let comparison = compare_reports(&combined, &codebase_only).unwrap();
    let codebase_issue = combined
        .issues
        .iter()
        .find(|issue| issue.analysis == "codebase")
        .expect("codebase issue should exist");
    let dataflow_issue = combined
        .issues
        .iter()
        .find(|issue| issue.analysis == "dataflow")
        .expect("dataflow issue should exist");
    assert_eq!(
        comparison.issues[&codebase_issue.id].state,
        reforge_schema::BaselineState::Unchanged
    );
    assert_eq!(
        comparison.issues[&dataflow_issue.id].state,
        reforge_schema::BaselineState::Unknown
    );
    assert_eq!(
        comparison.issues[&dataflow_issue.id].reason.as_deref(),
        Some("analysis_not_evaluated")
    );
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
fn cli_defaults_enable_a_small_preview_starter_set() {
    let defaults: toml::Value = toml::from_str(default_config()).unwrap();
    let enabled = value_at(&defaults, "rules.enable")
        .and_then(toml::Value::as_array)
        .unwrap()
        .iter()
        .filter_map(toml::Value::as_str)
        .collect::<Vec<_>>();

    assert_eq!(
        enabled,
        vec![
            "reforge.codebase.large_file",
            "reforge.codebase.long_function",
            "reforge.codebase.dependency_cycle",
            "reforge.codebase.similar_functions",
        ]
    );
}

#[test]
fn config_rejects_nested_unknown_keys() {
    let mut value: toml::Value = toml::from_str(default_config()).unwrap();
    apply_override(&mut value, "dataflow.search.max-path-stepz=2").unwrap();
    let error = validate_config(&value).unwrap_err().to_string();
    assert!(error.contains("dataflow.search.max-path-stepz"));
}

#[test]
fn config_rejects_invalid_nested_types_and_ranges() {
    for (override_value, expected) in [
        ("scope.include-hidden='yes'", "scope.include-hidden"),
        ("scope.ignore-paths=[1]", "scope.ignore-paths[0]"),
        ("codebase.preset='fast'", "codebase.preset"),
        (
            "codebase.function-similarity=1.2",
            "codebase.function-similarity",
        ),
        ("dataflow.fan-out.min-sinks=0", "dataflow.fan-out.min-sinks"),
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
        toml::from_str("version = 2\n[dataflow.search]\nmax-path-steps = 22\n").unwrap();
    merge_config(&mut defaults, configured.clone());
    assert_eq!(
        value_at(&defaults, "dataflow.search.max-path-steps").and_then(toml::Value::as_integer),
        Some(22)
    );
    assert_eq!(
        value_at(&defaults, "codebase.preset").and_then(toml::Value::as_str),
        Some("balanced")
    );
    assert_eq!(value_at(&defaults, "codebase.max-file-lines"), None);
    let effective = effective_config_with_preset(&configured).unwrap();
    assert_eq!(
        value_at(&effective, "codebase.max-file-lines").and_then(toml::Value::as_integer),
        Some(800)
    );
}

#[test]
fn removed_mode_and_packs_are_rejected() {
    for input in [
        "version = 2\n[dataflow]\nmode = 'observe'\n",
        "version = 2\n[packs.unity]\nmode = 'on'\n",
    ] {
        let value: toml::Value = toml::from_str(input).unwrap();
        assert!(validate_config(&value).is_err());
    }
}
