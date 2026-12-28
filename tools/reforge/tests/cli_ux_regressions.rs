mod common;

use common::{TestWorkspace, binary};

#[test]
fn custom_config_filename_is_accepted_without_basename_restriction() {
    let ws = TestWorkspace::new("custom-config-name");
    ws.write(
        "configs/custom-strict.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]\n[codebase]\npreset = \"strict\"\nchurn = \"off\"\n",
    );
    ws.write(
        "src/app.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    let cfg = ws.join("configs/custom-strict.toml");
    let cfg_str = cfg.to_str().unwrap();

    let validated = binary()
        .args([
            "config",
            "validate",
            ws.to_str().unwrap(),
            "--config",
            cfg_str,
        ])
        .output()
        .unwrap();
    assert!(
        validated.status.success(),
        "custom --config filename must validate: {}",
        String::from_utf8_lossy(&validated.stderr)
    );

    let shown = binary()
        .args([
            "config",
            "show",
            ws.to_str().unwrap(),
            "--config",
            cfg_str,
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        shown.status.success(),
        "config show with custom filename failed: {}",
        String::from_utf8_lossy(&shown.stderr)
    );
    let view: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(view["values"]["codebase"]["preset"], "strict");
    assert_eq!(view["values"]["codebase"]["max-function-lines"], 60);

    let analyzed = binary()
        .args([
            "analyze",
            ws.to_str().unwrap(),
            "--config",
            cfg_str,
            "--output",
            "json",
            "--reproducible",
        ])
        .output()
        .unwrap();
    assert!(
        analyzed.status.success(),
        "analyze with custom --config filename failed: {}",
        String::from_utf8_lossy(&analyzed.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&analyzed.stdout).unwrap();
    assert_eq!(report["issues"].as_array().unwrap().len(), 1);

    // Invalid legacy TOML via --config must fail cleanly without stale "Reforge 0.2" text.
    let legacy = ws.write("legacy.toml", "max-file-lines = 500\n");
    let bad = binary()
        .args([
            "config",
            "validate",
            ws.to_str().unwrap(),
            "--config",
            legacy.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(
        !stderr.contains("Reforge 0.2"),
        "stale error text: {stderr}"
    );
    assert!(
        stderr.contains("version = 2"),
        "expected schema error: {stderr}"
    );
}

#[test]
fn analyze_validates_gate_flags_before_scan_with_exit_code_two() {
    // Use a nonexistent path to prove validation happens before any workspace scan.
    let missing = std::env::temp_dir().join("reforge-nonexistent-pre-scan-check");

    for args in [
        vec!["analyze", missing.to_str().unwrap(), "--gate", "new"],
        vec![
            "analyze",
            missing.to_str().unwrap(),
            "--gate-rule",
            "reforge.codebase.large_file",
        ],
        vec!["analyze", "--not-a-real-flag"],
    ] {
        let output = binary().args(&args).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(2),
            "expected clap usage exit code 2 for {args:?}, got {:?}, stderr={}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stderr.contains("Error: error:"),
            "must not emit double error prefix for {args:?}: {stderr}"
        );
        assert!(
            !stderr.contains("failed to resolve analysis root"),
            "must fail before scanning workspace for {args:?}: {stderr}"
        );
    }
}

#[test]
fn analyze_multi_format_sidecars_emit_reproducible_reports_in_one_scan() {
    let ws = TestWorkspace::new("multi-sidecars");
    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]\n[codebase]\nchurn = \"off\"\n",
    );
    ws.write(
        "src/app.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );

    let json_a = ws.join("out-a/report.json");
    let sarif_a = ws.join("out-a/report.sarif");
    let html_a = ws.join("out-a/report.html");
    let json_b = ws.join("out-b/report.json");
    let sarif_b = ws.join("out-b/report.sarif");
    let html_b = ws.join("out-b/report.html");

    let run = |json: &std::path::Path,
               sarif: &std::path::Path,
               html: &std::path::Path,
               extra: &[&str]| {
        binary()
            .args([
                "analyze",
                ws.to_str().unwrap(),
                "--output",
                "human",
                "--json-output",
                json.to_str().unwrap(),
                "--sarif-output",
                sarif.to_str().unwrap(),
                "--html-output",
                html.to_str().unwrap(),
                "--reproducible",
            ])
            .args(extra)
            .output()
            .unwrap()
    };

    let first = run(&json_a, &sarif_a, &html_a, &[]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(
        String::from_utf8_lossy(&first.stdout)
            .contains(&format!("schema {}", reforge_schema::REPORT_SCHEMA_VERSION))
    );

    let second = run(&json_b, &sarif_b, &html_b, &[]);
    assert!(second.status.success());

    // All three sidecar formats must be valid and byte-identical under --reproducible.
    let json_bytes_a = std::fs::read(&json_a).unwrap();
    let sarif_bytes_a = std::fs::read(&sarif_a).unwrap();
    let html_bytes_a = std::fs::read(&html_a).unwrap();
    assert_eq!(json_bytes_a, std::fs::read(&json_b).unwrap());
    assert_eq!(sarif_bytes_a, std::fs::read(&sarif_b).unwrap());
    assert_eq!(html_bytes_a, std::fs::read(&html_b).unwrap());

    let parsed_json: serde_json::Value = serde_json::from_slice(&json_bytes_a).unwrap();
    assert_eq!(
        parsed_json["schema_version"],
        reforge_schema::REPORT_SCHEMA_VERSION
    );
    assert_eq!(parsed_json["issues"].as_array().unwrap().len(), 1);
    let parsed_sarif: serde_json::Value = serde_json::from_slice(&sarif_bytes_a).unwrap();
    assert_eq!(parsed_sarif["version"], "2.1.0");
    assert_eq!(
        parsed_sarif["runs"][0]["results"].as_array().unwrap().len(),
        1
    );
    assert!(String::from_utf8_lossy(&html_bytes_a).contains("<title>Reforge report"));

    // Sidecars must still be emitted even when a gate fails.
    let json_gate = ws.join("gate/report.json");
    let sarif_gate = ws.join("gate/report.sarif");
    let html_gate = ws.join("gate/report.html");
    let gated = run(
        &json_gate,
        &sarif_gate,
        &html_gate,
        &[
            "--gate",
            "all",
            "--gate-rule",
            "reforge.codebase.redefined_name",
        ],
    );
    assert!(!gated.status.success());
    assert!(json_gate.is_file());
    assert!(sarif_gate.is_file());
    assert!(html_gate.is_file());
}

#[test]
fn config_show_reflects_all_preset_driven_thresholds() {
    let ws = TestWorkspace::new("preset-config-show");
    let output = binary()
        .args([
            "config",
            "show",
            ws.to_str().unwrap(),
            "--output",
            "json",
            "--set",
            "codebase.preset=relaxed",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let view: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let codebase = &view["values"]["codebase"];
    assert_eq!(codebase["max-dir-files"], 60);
    assert_eq!(codebase["max-function-lines"], 120);
    assert_eq!(codebase["max-function-complexity"], 20);
    assert_eq!(codebase["max-nesting-depth"], 5);
    assert_eq!(codebase["max-type-lines"], 400);
    assert_eq!(codebase["min-module-functions"], 30);
    assert_eq!(codebase["min-clustered-function-percent"], 60);
    assert_eq!(codebase["function-similarity"], 0.9);
    assert_eq!(
        view["sources"]["codebase.max-function-lines"],
        "relaxed preset (cli --set)"
    );
    assert_eq!(
        view["sources"]["codebase.function-similarity"],
        "relaxed preset (cli --set)"
    );
}
