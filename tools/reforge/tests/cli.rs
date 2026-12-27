use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_reforge"))
}

fn fixture(name: &str) -> std::path::PathBuf {
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("reforge-analyze-{name}-{suffix}"));
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        "pub fn first(x:String){second(x)} pub fn second(x:String){third(x)} pub fn third(x:String){drop(x)}\n",
    )
    .unwrap();
    root
}

fn analyze(root: &std::path::Path, analysis: Option<&str>, output: &std::path::Path) {
    let mut command = binary();
    command.args(["analyze", root.to_str().unwrap()]);
    if let Some(analysis) = analysis {
        command.args(["--analysis", analysis]);
    }
    let result = command
        .args([
            "--output",
            "json",
            "--output-file",
            output.to_str().unwrap(),
            "--reproducible",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn issue_ids(path: &std::path::Path) -> std::collections::BTreeSet<String> {
    let report: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn help_exposes_the_single_analysis_vocabulary() {
    let output = binary().arg("--help").output().unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success());
    for command in ["analyze", "rules", "init", "config"] {
        assert!(help.contains(command));
    }
    assert!(help.contains("Codebase and Dataflow"));
    let analyze_help = binary().args(["analyze", "--help"]).output().unwrap();
    let analyze_help = String::from_utf8(analyze_help.stdout).unwrap();
    assert!(analyze_help.contains("--analysis"));
    assert!(!analyze_help.contains(&["--le", "ns"].concat()));
}

#[test]
fn combined_issue_set_is_the_union_and_inventory_is_not_duplicated() {
    let root = fixture("union");
    let codebase = root.join("codebase.json");
    let dataflow = root.join("dataflow.json");
    let combined = root.join("combined.json");
    analyze(&root, Some("codebase"), &codebase);
    analyze(&root, Some("dataflow"), &dataflow);
    let result = binary()
        .args([
            "analyze",
            root.to_str().unwrap(),
            "--analysis",
            "codebase",
            "--analysis",
            "dataflow",
            "--output",
            "json",
            "--output-file",
            combined.to_str().unwrap(),
            "--reproducible",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut expected = issue_ids(&codebase);
    expected.extend(issue_ids(&dataflow));
    assert_eq!(issue_ids(&combined), expected);
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&combined).unwrap()).unwrap();
    assert_eq!(report["summary"]["scanned_files"], 1);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn default_report_contains_only_codebase_coverage() {
    let root = fixture("default-codebase");
    let output = root.join("default.json");
    analyze(&root, None, &output);
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
    assert!(report["coverage"]["codebase"].is_object());
    assert!(report["coverage"]["dataflow"].is_null());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn removed_structure_vocabulary_is_rejected() {
    let root = fixture("removed-structure");
    let output = binary()
        .args(["analyze", root.to_str().unwrap(), "--analysis", "structure"])
        .output()
        .unwrap();
    assert!(!output.status.success());

    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[analysis]\nenabled = [\"codebase\"]\n[structure]\nmax-file-lines = 10\n",
    )
    .unwrap();
    let output = binary()
        .args(["config", "validate", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("unknown configuration key `structure`")
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn reproducible_json_is_byte_identical() {
    let root = fixture("reproducible");
    let first = root.join("first.json");
    let second = root.join("second.json");
    analyze(&root, None, &first);
    analyze(&root, None, &second);
    assert_eq!(
        std::fs::read(first).unwrap(),
        std::fs::read(second).unwrap()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn all_four_report_formats_are_emitted_from_the_same_command() {
    let root = fixture("formats");
    let schema_label = format!("schema {}", reforge_schema::REPORT_SCHEMA_VERSION);
    for (format, extension) in [
        ("human", "txt"),
        ("html", "html"),
        ("json", "json"),
        ("sarif", "sarif"),
    ] {
        let destination = root.join(format!("report.{extension}"));
        let output = binary()
            .args([
                "analyze",
                root.to_str().unwrap(),
                "--analysis",
                "codebase",
                "--output",
                format,
                "--output-file",
                destination.to_str().unwrap(),
                "--reproducible",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{format}");
        let bytes = std::fs::read(&destination).unwrap();
        assert!(!bytes.is_empty(), "{format}");
        match format {
            "json" | "sarif" => {
                let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                if format == "sarif" {
                    assert!(
                        value["runs"][0]["results"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .all(|result| result.get("level").is_none())
                    );
                }
            }
            "html" => assert!(String::from_utf8_lossy(&bytes).contains("<title>Reforge report")),
            "human" => assert!(String::from_utf8_lossy(&bytes).contains(&schema_label)),
            _ => unreachable!(),
        }
    }
    // Removed YAML output format must be rejected with exit code 2.
    let yaml_rejected = binary()
        .args([
            "analyze",
            root.to_str().unwrap(),
            "--output",
            "yaml",
        ])
        .output()
        .unwrap();
    assert_eq!(yaml_rejected.status.code(), Some(2));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn baseline_with_a_different_analysis_set_is_compared_per_analysis() {
    let root = fixture("baseline");
    let baseline = root.join("codebase.json");
    analyze(&root, Some("codebase"), &baseline);
    let output = binary()
        .args([
            "analyze",
            root.to_str().unwrap(),
            "--analysis",
            "dataflow",
            "--baseline",
            baseline.to_str().unwrap(),
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["baseline_comparison"]["issues"].is_object());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn old_producer_baseline_is_rejected_with_migration_guidance() {
    let root = fixture("old-baseline");
    let baseline = root.join("baseline.json");
    analyze(&root, Some("codebase"), &baseline);
    let mut report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&baseline).unwrap()).unwrap();
    report["producer"]["name"] = "reforge-scan.core".into();
    std::fs::write(&baseline, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    let output = binary()
        .args([
            "analyze",
            root.to_str().unwrap(),
            "--analysis",
            "codebase",
            "--baseline",
            baseline.to_str().unwrap(),
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(error.contains("baseline producer does not match"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn config_show_reports_effective_value_sources() {
    let root = fixture("config-show");
    let output = binary()
        .args([
            "config",
            "show",
            root.to_str().unwrap(),
            "--output",
            "json",
            "--set",
            "dataflow.search.max-path-steps=22",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let view: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(view["values"]["dataflow"]["search"]["max-path-steps"], 22);
    assert_eq!(
        view["sources"]["dataflow.search.max-path-steps"],
        "cli --set"
    );
    assert_eq!(view["values"]["codebase"]["max-file-lines"], 800);
    assert_eq!(
        view["sources"]["codebase.max-file-lines"],
        "balanced preset (built-in default)"
    );
    assert_eq!(view["sources"]["codebase.preset"], "built-in default");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn removed_commands_and_legacy_config_are_explicit_errors() {
    let root = fixture("config-migrate");
    std::fs::write(
        root.join("reforge-scan.toml"),
        "max-file-lines = 700\nignore-paths = ['vendor']\n",
    )
    .unwrap();
    std::fs::write(
        root.join("reforge-flow.toml"),
        "mode = 'observe'\nmax-hops = 4\nprotected-paths = []\nadapter-paths = []\nsink-symbols = []\nexemptions = []\nignore-paths = []\nsuppressions = []\n",
    )
    .unwrap();
    std::fs::write(
        root.join("reforge-unity.toml"),
        "[unity]\nmode = 'on'\nmax-scene-objects = 1200\n",
    )
    .unwrap();
    let migrated = binary()
        .args(["config", "migrate", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!migrated.status.success());
    assert!(String::from_utf8_lossy(&migrated.stderr).contains("unrecognized subcommand"));
    for name in [
        "reforge-scan.toml",
        "reforge-flow.toml",
        "reforge-unity.toml",
    ] {
        assert!(root.join(name).is_file());
    }
    assert!(!root.join("reforge.toml").exists());
    let validated = binary()
        .args(["config", "validate", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        validated.status.success(),
        "legacy files are not auto-discovered"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn explicit_preview_gate_ratchets_code_growth_and_rejects_scope_or_coverage_gaps() {
    let root = fixture("repository-gate");
    let config = root.join("reforge.toml");
    std::fs::write(&config, "version = 2\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]\n[codebase]\nchurn = \"off\"\n").unwrap();
    std::fs::write(root.join("src/broken.sh"), "if then\n").unwrap();
    let source = root.join("src/checks.py");
    std::fs::write(&source, "def check(): pass\ndef check(): pass\n").unwrap();
    let baseline = root.join("baseline.json");
    analyze(&root, Some("codebase"), &baseline);
    let current = root.join("current.json");
    let run = |mode: &str, extra: &[&str]| {
        let mut command = binary();
        command.args([
            "analyze",
            root.to_str().unwrap(),
            "--analysis",
            "codebase",
            "--gate",
            mode,
            "--gate-rule",
            "reforge.codebase.redefined_name",
            "--output",
            "json",
            "--output-file",
            current.to_str().unwrap(),
            "--reproducible",
        ]);
        if mode == "new" {
            command.args(["--baseline", baseline.to_str().unwrap()]);
        }
        command.args(extra).output().unwrap()
    };
    assert!(!run("all", &[]).status.success());
    assert!(
        current.is_file(),
        "failed gates must still write the report"
    );
    assert!(run("new", &[]).status.success());
    std::fs::write(root.join("src/new.py"), "def fresh(): pass\n").unwrap();
    let result = run("new", &[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    std::fs::write(
        root.join("src/new.py"),
        "def fresh(): pass\ndef fresh(): pass\n",
    )
    .unwrap();
    assert!(!run("new", &[]).status.success());
    let report: reforge_schema::Report =
        serde_json::from_slice(&std::fs::read(&current).unwrap()).unwrap();
    assert!(
        report
            .baseline_comparison
            .unwrap()
            .issues
            .values()
            .any(|entry| entry.state == reforge_schema::BaselineState::New)
    );
    std::fs::remove_file(root.join("src/new.py")).unwrap();
    std::fs::write(&source, "def check(): pass\n").unwrap();
    assert!(run("new", &[]).status.success());
    std::fs::write(root.join(".ignore"), "src/checks.py\n").unwrap();
    let changed_scope = run("new", &[]);
    assert!(!changed_scope.status.success());
    assert!(String::from_utf8_lossy(&changed_scope.stderr).contains("scope"));
    std::fs::remove_file(root.join(".ignore")).unwrap();
    std::fs::write(&source, "def broken(:\n").unwrap();
    let diagnostics = root.join("diagnostics.json");
    let incomplete = run(
        "all",
        &["--diagnostics-output", diagnostics.to_str().unwrap()],
    );
    let details: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&diagnostics).unwrap()).unwrap();
    assert!(
        details["parse_failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|failure| failure["path"] == "src/checks.py")
    );
    assert!(!incomplete.status.success());
    assert!(String::from_utf8_lossy(&incomplete.stderr).contains("incomplete coverage"));
    std::fs::write(&source, "def check(): pass\n").unwrap();
    let disabled = run("all", &["--set", "rules.enable=[]"]);
    assert!(!disabled.status.success());
    assert!(String::from_utf8_lossy(&disabled.stderr).contains("rules.enable"));
    assert!(
        !run("all", &["--gate-rule", "reforge.codebase.typo"])
            .status
            .success()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn explicit_gate_compares_only_selected_evidence_in_aggregated_issues() {
    let root = fixture("gate-evidence");
    std::fs::write(root.join("reforge.toml"), "version = 2\n[rules]\nenable = [\"reforge.codebase.long_function\", \"reforge.codebase.complex_function\"]\n[codebase]\nchurn = \"off\"\nmax-function-lines = 2\nmax-function-complexity = 1\n").unwrap();
    let source = root.join("src/check.py");
    std::fs::write(
        &source,
        "def check(x, y):\n    value = x\n    return value\n",
    )
    .unwrap();
    let baseline = root.join("baseline.json");
    analyze(&root, Some("codebase"), &baseline);
    std::fs::write(
        &source,
        "def check(x, y):\n    if x and y: return x\n    return y\n",
    )
    .unwrap();
    let output = binary()
        .args([
            "analyze",
            root.to_str().unwrap(),
            "--analysis",
            "codebase",
            "--baseline",
            baseline.to_str().unwrap(),
            "--gate",
            "new",
            "--gate-rule",
            "reforge.codebase.long_function",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: reforge_schema::Report = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report.issues.iter().any(|issue| issue.evidence.len() > 1));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn glob_exclusions_apply_to_both_analyses_and_reject_invalid_patterns() {
    let root = fixture("glob-scope");
    std::fs::create_dir_all(root.join("cases/deep")).unwrap();
    std::fs::write(root.join("cases/deep/bad.rs"), [0xff]).unwrap();
    std::fs::write(root.join("src/generated.rs"), [0xff]).unwrap();
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[scope]\nignore-paths = ['cases/**', '**/generated.*']\n",
    )
    .unwrap();
    let result = binary()
        .args([
            "analyze",
            root.to_str().unwrap(),
            "--analysis",
            "codebase",
            "--analysis",
            "dataflow",
            "--output",
            "json",
            "--reproducible",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["summary"]["scanned_files"], 1);
    for analysis in ["codebase", "dataflow"] {
        assert_eq!(report["coverage"][analysis]["scanned_files"], 1);
    }
    let result = binary()
        .args([
            "analyze",
            root.to_str().unwrap(),
            "--ignore-path",
            "[invalid",
        ])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("invalid glob"));
    std::fs::remove_dir_all(root).unwrap();
}
