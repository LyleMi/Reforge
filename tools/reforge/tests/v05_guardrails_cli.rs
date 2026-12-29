mod common;

use std::io::Write;
use std::process::{Output, Stdio};

use common::{TestWorkspace, binary};

fn run_with_stdin(args: &[&str], stdin_bytes: &[u8], extra_env: &[(&str, &str)]) -> Output {
    let mut cmd = binary();
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for &(k, v) in extra_env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("reforge binary should spawn");
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(stdin_bytes).unwrap();
    }
    child.wait_with_output().unwrap()
}

#[test]
fn init_default_agent_guard_profile_does_not_weaken_check() {
    let ws = TestWorkspace::git_repo("init-profile");
    ws.write("src/app.py", "def ok():\n    return 1\n");
    ws.commit_all("initial");

    let init_out = binary()
        .args(["init", ws.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(
        init_out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&init_out.stderr)
    );
    let generated_toml: toml::Value =
        toml::from_str(&std::fs::read_to_string(ws.join("reforge.toml")).unwrap()).unwrap();
    assert_eq!(
        generated_toml["rules"]["enable"].as_array().unwrap().len(),
        11,
        "default agent-guard profile must expand to all 11 deterministic stable rules"
    );
    ws.commit_all("add generated reforge.toml");

    // Introduce `redefined_name` (in `agent-guard` and the 12 default check rules, NOT in the 4 starter rules).
    ws.write(
        "src/app.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    let (check_out, check_json) = ws.check_json(&[]);
    assert_eq!(
        check_out.status.code(),
        Some(1),
        "reforge init default agent-guard profile (13 stable rules) must NOT weaken check below its 12 default deterministic check rules: {check_json}"
    );
    assert!(
        check_json["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["rule"] == "reforge.codebase.redefined_name"),
        "{check_json}"
    );

    // Starter and full profiles also generate valid configs.
    let starter = binary()
        .args([
            "init",
            ws.to_str().unwrap(),
            "--profile",
            "starter",
            "--force",
        ])
        .output()
        .unwrap();
    assert_eq!(starter.status.code(), Some(0));
    let starter_toml: toml::Value =
        toml::from_str(&std::fs::read_to_string(ws.join("reforge.toml")).unwrap()).unwrap();
    assert_eq!(starter_toml["rules"]["enable"].as_array().unwrap().len(), 4);

    let full = binary()
        .args(["init", ws.to_str().unwrap(), "--profile", "full", "--force"])
        .output()
        .unwrap();
    assert_eq!(full.status.code(), Some(0));
    let validate = binary()
        .args(["config", "validate", ws.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(validate.status.code(), Some(0));
}

#[test]
fn hook_stop_handles_agents_loop_guards_findings_broken_config_and_skip_env() {
    let ws = TestWorkspace::git_repo("hook-stop");
    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]\n[codebase]\nchurn = \"off\"\n",
    );
    ws.write("src/app.py", "def ok():\n    return 1\n");
    ws.commit_all("clean baseline");

    let cwd_str = ws.to_str().unwrap();
    let claude_payload = serde_json::json!({"stop_hook_active": false, "cwd": cwd_str}).to_string();
    let agy_payload = format!(
        "\u{feff}{}",
        serde_json::json!({
            "continuationActive": false,
            "terminationReason": "NO_TOOL_CALL",
            "cwd": cwd_str
        })
    );

    // 1. Clean repo -> pass (empty for claude, {} for agy).
    let clean_claude = run_with_stdin(
        &["hook", "stop", "--agent", "claude"],
        claude_payload.as_bytes(),
        &[],
    );
    assert_eq!(clean_claude.status.code(), Some(0));
    assert!(clean_claude.stdout.is_empty());

    let clean_agy = run_with_stdin(
        &["hook", "stop", "--agent", "agy"],
        agy_payload.as_bytes(),
        &[],
    );
    assert_eq!(clean_agy.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&clean_agy.stdout).trim(), "{}");

    // 2. Dirty repo with finding -> blocks claude/dsh/codex with "block", agy with "continue".
    ws.write(
        "src/app.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    for agent in ["claude", "dsh", "codex"] {
        let out = run_with_stdin(
            &["hook", "stop", "--agent", agent],
            claude_payload.as_bytes(),
            &[],
        );
        assert_eq!(out.status.code(), Some(0), "{agent}");
        let resp: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(resp["decision"], "block", "{agent}: {resp}");
        assert!(
            resp["reason"]
                .as_str()
                .unwrap()
                .contains("reforge.codebase.redefined_name"),
            "{agent}: {resp}"
        );
    }

    let agy_block = run_with_stdin(
        &["hook", "stop", "--agent", "agy"],
        agy_payload.as_bytes(),
        &[],
    );
    assert_eq!(agy_block.status.code(), Some(0));
    let agy_resp: serde_json::Value = serde_json::from_slice(&agy_block.stdout).unwrap();
    assert_eq!(agy_resp["decision"], "continue");
    assert!(
        agy_resp["reason"]
            .as_str()
            .unwrap()
            .contains("reforge.codebase.redefined_name")
    );

    // 2b. `agy` falls back to `workspacePaths[0]` when `cwd` is omitted/empty.
    let agy_ws_payload = serde_json::json!({
        "continuationActive": false,
        "terminationReason": "NO_TOOL_CALL",
        "cwd": "",
        "workspacePaths": [cwd_str]
    })
    .to_string();
    let agy_ws_block = run_with_stdin(
        &["hook", "stop", "--agent", "agy"],
        agy_ws_payload.as_bytes(),
        &[],
    );
    assert_eq!(agy_ws_block.status.code(), Some(0));
    let agy_ws_resp: serde_json::Value = serde_json::from_slice(&agy_ws_block.stdout).unwrap();
    assert_eq!(agy_ws_resp["decision"], "continue");
    assert!(
        agy_ws_resp["reason"]
            .as_str()
            .unwrap()
            .contains("reforge.codebase.redefined_name")
    );

    // 3. Loop guard (`stop_hook_active: true` / `continuationActive: true`) -> skips cleanly.
    let loop_claude = serde_json::json!({"stop_hook_active": true, "cwd": cwd_str}).to_string();
    let loop_out = run_with_stdin(
        &["hook", "stop", "--agent", "claude"],
        loop_claude.as_bytes(),
        &[],
    );
    assert_eq!(loop_out.status.code(), Some(0));
    assert!(loop_out.stdout.is_empty());

    // 4. `REFORGE_STOP_HOOK_SKIP=1` skips cleanly.
    let skip_out = run_with_stdin(
        &["hook", "stop", "--agent", "claude"],
        claude_payload.as_bytes(),
        &[("REFORGE_STOP_HOOK_SKIP", "1")],
    );
    assert_eq!(skip_out.status.code(), Some(0));
    assert!(skip_out.stdout.is_empty());

    // 5. Broken `reforge.toml` MUST FAIL CLOSED (never bypass stop hook!).
    ws.write("reforge.toml", "version = 999\n[invalid\n");
    let broken_claude = run_with_stdin(
        &["hook", "stop", "--agent", "claude"],
        claude_payload.as_bytes(),
        &[],
    );
    assert_eq!(broken_claude.status.code(), Some(0));
    let broken_resp: serde_json::Value = serde_json::from_slice(&broken_claude.stdout).unwrap();
    assert_eq!(broken_resp["decision"], "block");
    assert!(
        broken_resp["reason"]
            .as_str()
            .unwrap()
            .contains("fail-closed"),
        "broken config must fail closed: {broken_resp}"
    );

    let broken_agy = run_with_stdin(
        &["hook", "stop", "--agent", "agy"],
        agy_payload.as_bytes(),
        &[],
    );
    assert_eq!(broken_agy.status.code(), Some(0));
    let broken_agy_resp: serde_json::Value = serde_json::from_slice(&broken_agy.stdout).unwrap();
    assert_eq!(broken_agy_resp["decision"], "continue");
}

#[test]
fn summary_renders_check_and_analyze_with_coverage_and_stale_suppressions() {
    let ws = TestWorkspace::git_repo("summary-cmd");
    ws.write(
        "reforge.toml",
        r#"version = 2
[rules]
enable = ["reforge.codebase.redefined_name"]
[codebase]
churn = "off"
[[suppressions]]
rule = "reforge.codebase.redefined_name"
path = "src/suppressed.py"
reason = "intentional"
"#,
    );
    ws.write(
        "src/suppressed.py",
        "def s():\n    return 1\n\ndef s():\n    return 2\n",
    );
    ws.commit_all("baseline");

    ws.write(
        "src/new_bad.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    ws.write("src/broken.py", "def broken(:\n");

    let check_json_path = ws.join("out/check.json");
    let check_out = binary()
        .args([
            "check",
            ws.to_str().unwrap(),
            "--allow-config-changes",
            "--output",
            "json",
            "--output-file",
            check_json_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(check_out.status.code(), Some(1));

    let check_md = ws.join("out/check-summary.md");
    let count_file = ws.join("out/count.txt");
    let sum_check = binary()
        .args([
            "summary",
            "--input",
            check_json_path.to_str().unwrap(),
            "--mode",
            "check",
            "--output-file",
            check_md.to_str().unwrap(),
            "--findings-count-file",
            count_file.to_str().unwrap(),
            "--exit-code",
            "1",
        ])
        .output()
        .unwrap();
    assert_eq!(
        sum_check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&sum_check.stderr)
    );
    assert_eq!(std::fs::read_to_string(&count_file).unwrap().trim(), "1");
    let check_summary = std::fs::read_to_string(&check_md).unwrap();
    assert!(check_summary.contains("## Reforge (`check`)"));
    assert!(check_summary.contains("### Coverage receipts"));
    assert!(check_summary.contains("parse_failure"));
    assert!(check_summary.contains("**Suppressions:** `1`"));
    assert!(check_summary.contains("**Config changes allowed:** `true`"));

    // Analyze summary with stale `unused_config_suppressions` (Schema 28 report).
    let mut evidence = reforge_schema::Evidence::new(
        "reforge.codebase.redefined_name",
        "redef:src/new_bad.py:dup",
        "duplicate definition",
    );
    evidence.locations.push(reforge_schema::Location {
        path: "src/new_bad.py".into(),
        line: Some(4),
        symbol: None,
    });
    let issue = reforge_schema::Issue::new(reforge_schema::IssueInput {
        kind: reforge_schema::IssueKind::Advisory,
        analysis: "codebase".into(),
        family: "reforge.codebase.redefined_name".into(),
        subject: reforge_schema::Subject::File {
            entity: reforge_schema::EntityRef::new("file:src/new_bad.py", "src/new_bad.py", None),
        },
        title: "Redefined name".into(),
        guidance: "Remove duplicate definitions.".into(),
        evidence: vec![evidence],
    });
    let coverage = std::collections::BTreeMap::from([(
        "codebase".into(),
        reforge_schema::AnalysisCoverage {
            status: reforge_schema::CoverageStatus::Partial,
            scanned_files: 3,
            languages: std::collections::BTreeMap::from([(
                "python".into(),
                reforge_schema::LanguageCoverage {
                    status: reforge_schema::CoverageStatus::Partial,
                    files: 3,
                    functions: 4,
                    capabilities: std::collections::BTreeMap::new(),
                    limitations: vec![reforge_schema::CoverageLimitation {
                        code: "parse_failure".into(),
                        count: 1,
                        message: "source files could not be parsed".into(),
                    }],
                },
            )]),
            rules: std::collections::BTreeMap::from([(
                "reforge.codebase.redefined_name".into(),
                reforge_schema::RuleExecution {
                    status: reforge_schema::CoverageStatus::Partial,
                    maturity: reforge_schema::RuleMaturity::Stable,
                    enabled_source: reforge_schema::RuleActivation::Enable,
                    observations: Vec::new(),
                    limitations: vec![reforge_schema::CoverageLimitation {
                        code: "parse_failure".into(),
                        count: 1,
                        message: "source files could not be parsed".into(),
                    }],
                },
            )]),
            limitations: vec![reforge_schema::CoverageLimitation {
                code: "parse_failure".into(),
                count: 1,
                message: "source files could not be parsed".into(),
            }],
        },
    )]);
    let analyze_report = reforge_schema::Report::new(reforge_schema::ReportInput {
        producer: reforge_schema::Producer {
            name: "reforge.analyze".into(),
            version: "0.5.0".into(),
            revision: None,
        },
        target: reforge_schema::Target {
            root: "/work".into(),
            workspace_identity: "rw5-summary-test".into(),
            source_revision: None,
        },
        provenance: reforge_schema::ReportProvenance {
            identity_scheme: reforge_schema::IDENTITY_SCHEME.into(),
            scope_digest: "scope7-summary".into(),
            analyses: std::collections::BTreeMap::from([(
                "codebase".into(),
                reforge_schema::AnalysisProvenance {
                    config_digest: "cfg7-codebase".into(),
                    policy_digest: "pol7-codebase".into(),
                },
            )]),
            rules: std::collections::BTreeMap::from([(
                "reforge.codebase.redefined_name".into(),
                reforge_schema::RuleProvenance {
                    semantic_version: "1.0.0".into(),
                    evaluation_digest: "eval7-redefined".into(),
                },
            )]),
        },
        suppression: reforge_schema::SuppressionSummary {
            evidence_count: 1,
            by_rule: std::collections::BTreeMap::from([(
                "reforge.codebase.redefined_name".into(),
                1,
            )]),
            unused_config_suppressions: vec![
                "reforge.codebase.dependency_hub @ old/file.rs".into(),
            ],
        },
        coverage,
        issues: vec![issue],
    });
    let analyze_path = ws.write(
        "out/analyze.json",
        &serde_json::to_string_pretty(&analyze_report).unwrap(),
    );
    let sum_analyze = binary()
        .args([
            "summary",
            "--input",
            analyze_path.to_str().unwrap(),
            "--mode",
            "analyze",
            "--sarif-file",
            "out/report.sarif",
        ])
        .output()
        .unwrap();
    assert_eq!(sum_analyze.status.code(), Some(0));
    let analyze_md = String::from_utf8(sum_analyze.stdout).unwrap();
    assert!(analyze_md.contains("## Reforge (`analyze`)"));
    assert!(analyze_md.contains("### Coverage receipts"));
    assert!(analyze_md.contains("parse_failure"));
    assert!(analyze_md.contains("### Stale suppressions"));
    assert!(analyze_md.contains("reforge.codebase.dependency_hub @ old/file.rs"));
    assert!(analyze_md.contains("out/report.sarif"));

    // Invalid JSON input must exit 2.
    let invalid_path = ws.write("out/bad.json", "{not valid json");
    let invalid_out = binary()
        .args([
            "summary",
            "--input",
            invalid_path.to_str().unwrap(),
            "--mode",
            "check",
        ])
        .output()
        .unwrap();
    assert_eq!(invalid_out.status.code(), Some(2));
}

#[test]
fn rules_command_exposes_check_local_rules_end_to_end() {
    let rules_out = binary()
        .args(["rules", "--output", "json"])
        .output()
        .unwrap();
    assert_eq!(rules_out.status.code(), Some(0));
    let rules: Vec<serde_json::Value> = serde_json::from_slice(&rules_out.stdout).unwrap();
    for local_rule in [
        "reforge.anti_gaming.config_tampering",
        "reforge.anti_gaming.test_weakening",
        "reforge.anti_gaming.coverage_regression",
        "reforge.architecture.surface_ratchet",
    ] {
        assert!(
            rules.iter().any(|r| r["rule"] == local_rule),
            "reforge rules must expose {local_rule}"
        );
    }
}
