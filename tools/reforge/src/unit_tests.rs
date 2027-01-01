use std::collections::BTreeMap;

use super::configuration::resolve_analyze_config;
use super::gate::gate_failures;
use super::*;

pub(crate) fn test_report(issues: Vec<reforge_schema::Issue>) -> Report {
    test_report_with_activation(issues, reforge_schema::RuleActivation::Enable)
}

pub(crate) fn test_report_with_activation(
    issues: Vec<reforge_schema::Issue>,
    activation: reforge_schema::RuleActivation,
) -> Report {
    let rules: BTreeMap<String, reforge_schema::RuleProvenance> = issues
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
    let rule_coverage = rules
        .keys()
        .map(|rule| {
            (
                rule.clone(),
                reforge_schema::RuleExecution {
                    status: reforge_schema::CoverageStatus::Observed,
                    maturity: reforge_schema::RuleMaturity::Stable,
                    enabled_source: activation,
                    observations: Vec::new(),
                    limitations: Vec::new(),
                },
            )
        })
        .collect();
    let coverage = BTreeMap::from([(
        "codebase".into(),
        reforge_schema::AnalysisCoverage {
            status: reforge_schema::CoverageStatus::Observed,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules: rule_coverage,
            limitations: Vec::new(),
        },
    )]);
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
        provenance: reforge_schema::ReportProvenance {
            identity_scheme: reforge_schema::IDENTITY_SCHEME.into(),
            scope_digest: "scope7-test".into(),
            analyses: BTreeMap::from([(
                "codebase".into(),
                reforge_schema::AnalysisProvenance {
                    config_digest: "cfg7-codebase".into(),
                    policy_digest: "pol7-codebase".into(),
                },
            )]),
            rules,
        },
        suppression: reforge_schema::SuppressionSummary::default(),
        coverage,
        issues,
    })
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
    test_report(vec![issue])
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
fn config_resolution_overrides_presets_and_validation() {
    let resolve = |overrides: &[&str], materialize: bool| {
        let owned: Vec<String> = overrides.iter().map(|s| (*s).to_owned()).collect();
        Config::resolve_layered(api::LayeredConfigOptions {
            default_profile: Some("starter"),
            overrides: &owned,
            materialize_preset_thresholds: materialize,
            ..Default::default()
        })
    };

    // Starter defaults.
    let defaults = resolve(&[], false).unwrap();
    let default_json = defaults.effective_json().unwrap();
    assert_eq!(default_json["rules"]["profile"].as_str(), Some("starter"));
    assert_eq!(
        defaults.config.effective_enabled_rules(),
        BTreeSet::from([
            "reforge.codebase.large_file".to_owned(),
            "reforge.codebase.long_function".to_owned(),
            "reforge.codebase.dependency_cycle".to_owned(),
            "reforge.codebase.duplicate_file".to_owned(),
        ])
    );

    // Nested override + bare-word preset + materialized preset thresholds.
    let over = resolve(&["codebase.max-file-lines=700"], false).unwrap();
    assert_eq!(over.config.effective_thresholds().max_file_lines, 700);
    let strict = resolve(&["codebase.preset=strict"], true).unwrap();
    let strict_json = strict.effective_json().unwrap();
    assert_eq!(
        strict_json["codebase"]["max-file-lines"].as_i64(),
        Some(1_200)
    );
    assert_eq!(
        strict
            .sources
            .get("codebase.max-function-lines")
            .map(String::as_str),
        Some("strict preset (cli --set)")
    );

    // Malformed, unknown, and invalid-type overrides fail cleanly.
    for bad in [
        "rules.enable=[unclosed",
        "codebase.preset=\"unterminated",
        "codebase.max-file-lines=12abc",
        "codebase.preset=",
        "codebase.max-file-linez=2",
        "scope.include-hidden='yes'",
        "scope.ignore-paths=[1]",
        "codebase.preset='fast'",
        "codebase.max-file-lines=0",
    ] {
        assert!(resolve(&[bad], false).is_err(), "{bad}");
    }

    // Removed sections and unknown suppression rules are rejected.
    assert_eq!(
        Config::parse_toml("version = 2\n[analysis]\nlenses = ['codebase']\n")
            .unwrap_err()
            .to_string(),
        "`analysis.lenses` was removed; use `analysis.enabled`"
    );
    for bad_toml in [
        "version = 2\n[dataflow.search]\nmax-path-steps = 24\n",
        "version = 2\n[packs.unity]\nmode = 'on'\n",
        "version = 2\n[[suppressions]]\nrule = \"reforge.codebase.not_a_rule\"\npath = \"src/**\"\nreason = \"t\"\n",
    ] {
        assert!(Config::parse_toml(bad_toml).is_err(), "{bad_toml}");
    }

    // Discovered config overlays built-in defaults & handles profile/disable/enforce merges.
    let dir = crate::test_support::TestGitRepo::temp_dir("cfg-merge");
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    for (toml_text, exp_en, exp_enf) in [
        (
            "version = 2\n[rules]\nprofile = \"starter\"\ndisable = [\"reforge.codebase.large_file\"]\n",
            3,
            0,
        ),
        (
            "version = 2\n[rules]\nprofile = \"starter\"\nenforce = [\"reforge.codebase.large_file\"]\n",
            4,
            1,
        ),
        (
            "version = 2\n[rules]\nenforce = [\"reforge.codebase.large_file\"]\n",
            1,
            1,
        ),
        (
            "version = 2\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]\n",
            1,
            0,
        ),
    ] {
        std::fs::write(dir.join("reforge.toml"), toml_text).unwrap();
        let (_, layered) = resolve_analyze_config(None, &dir, &[], false).unwrap();
        assert_eq!(
            (
                layered.config.effective_enabled_rules().len(),
                layered.config.enforced_rules().len()
            ),
            (exp_en, exp_enf)
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clap_errors_stay_typed_and_analyze_reports_both_gate_failures() {
    for args in [
        vec!["reforge", "analyze", "--unknown-flag"],
        vec!["reforge", "analyze", ".", "--gate", "new"],
        vec![
            "reforge",
            "analyze",
            ".",
            "--gate-rule",
            "reforge.codebase.large_file",
        ],
    ] {
        let err = run_from(args).unwrap_err();
        assert!(matches!(err, CliError::Clap(_)) && err.exit_code() == ExitCode::from(2));
    }

    let mut policy = gate_report(reforge_schema::IssueKind::Policy);
    policy.baseline_comparison = Some(reforge_schema::BaselineComparison {
        issues: BTreeMap::new(),
    });
    assert_eq!(gate_failures(&policy, Some(GateArg::New)).unwrap(), 1);

    let dir = crate::test_support::TestGitRepo::temp_dir("both-gates");
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(
        dir.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.long_function\"]\nenforce = [\"reforge.codebase.redefined_name\"]\n[codebase]\nmax-function-lines = 2\n",
    ).unwrap();
    std::fs::write(
        dir.join("app.py"),
        "def dup():\n    a = 1\n    b = 2\n    return a + b\n\ndef dup():\n    return 2\n",
    )
    .unwrap();
    let out_file = dir.join("out.json");
    let err = run_from([
        "reforge",
        "analyze",
        dir.to_str().unwrap(),
        "--output",
        "json",
        "--output-file",
        out_file.to_str().unwrap(),
        "--gate",
        "all",
        "--gate-rule",
        "reforge.codebase.long_function",
    ])
    .unwrap_err();
    assert!(matches!(err, CliError::GateFailure(_)));
    let msg = err.to_string();
    assert!(msg.contains("repository gate failed:") && msg.contains("analysis gate failed with"));
    let _ = std::fs::remove_dir_all(&dir);
}
