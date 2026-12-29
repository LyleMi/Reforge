mod common;

use common::{TestWorkspace, binary, finding_messages};

#[test]
fn check_baseline_without_reforge_toml_preserves_default_check_rules() {
    let ws = TestWorkspace::git_repo("baseline-default-rules");
    ws.write("app.py", "def ok():\n    return 1\n");
    ws.commit_all("clean baseline");

    let baseline_path = ws.join("baseline.json");
    let baseline = baseline_path.to_str().unwrap();
    let base_out = binary()
        .args([
            "analyze",
            ws.to_str().unwrap(),
            "--output",
            "json",
            "--reproducible",
            "--output-file",
            baseline,
        ])
        .output()
        .unwrap();
    assert!(
        base_out.status.success(),
        "{}",
        String::from_utf8_lossy(&base_out.stderr)
    );

    // Introduce redefined_name (in the 12 default check rules, NOT in the 4 starter rules).
    ws.write(
        "app.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    let (out, parsed) = ws.check_json(&["--baseline", baseline]);
    assert!(
        !out.status.success(),
        "check --baseline without reforge.toml must NOT drop non-starter default check rules: {parsed}"
    );
    let has_redefined = parsed["findings"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|f| f["rule"] == "reforge.codebase.redefined_name")
    });
    let has_unknown = parsed["unknown_baseline"]
        .as_array()
        .is_some_and(|items| !items.is_empty());
    assert!(
        has_redefined || has_unknown,
        "expected redefined_name finding or fail-closed unknown baseline, got: {parsed}"
    );
}

#[test]
fn check_config_tampering_structural_diff_and_parent_config_discovery() {
    let ws = TestWorkspace::git_repo("structural-tamper");
    ws.write(
        "reforge.toml",
        r#"version = 2
[scope]
ignore-paths = [
  "vendor/**",
]
[rules]
enable = [
  "reforge.codebase.large_file",
]
disable = [
  "reforge.codebase.duplicate_file",
]
[codebase]
preset = "balanced"
churn = "off"
[architecture.ratchets]
forbid-new-cli-flags = true
"#,
    );
    ws.write("subpkg/app.py", "def ok():\n    return 1\n");
    ws.commit_all("baseline");

    // 1. Tightening config (stricter threshold + removing a rule from disable) must PASS.
    ws.write(
        "reforge.toml",
        r#"version = 2
[scope]
ignore-paths = [
  "vendor/**",
]
[rules]
enable = [
  "reforge.codebase.large_file",
]
disable = []
[codebase]
preset = "balanced"
churn = "off"
max-file-lines = 300
max-function-lines = 60
[architecture.ratchets]
forbid-new-cli-flags = true
"#,
    );
    let (strict_out, strict_json) = ws.check_json(&[]);
    assert!(
        strict_out.status.success(),
        "stricter thresholds and removing from disable must pass: {strict_json}"
    );

    // 2. Weakening inside multi-line arrays, exclude-tests, preset, ratchet must FAIL.
    ws.write(
        "reforge.toml",
        r#"version = 2
[scope]
exclude-tests = true
ignore-paths = [
  "vendor/**",
  "subpkg/app.py",
]
[rules]
enable = [
  "reforge.codebase.large_file",
]
disable = [
  "reforge.codebase.duplicate_file",
  "reforge.codebase.complex_function",
]
[codebase]
preset = "relaxed"
churn = "off"
[architecture.ratchets]
forbid-new-cli-flags = false
"#,
    );
    let (weak_out, weak_json) = ws.check_json(&[]);
    assert!(!weak_out.status.success());
    let messages = finding_messages(&weak_json);
    for expected in [
        "exclude-tests = true",
        "subpkg/app.py",
        "reforge.codebase.complex_function",
        "weakens codebase preset",
        "forbid-new-cli-flags",
    ] {
        assert!(
            messages.iter().any(|m| m.contains(expected)),
            "expected `{expected}` in {messages:?}"
        );
    }

    // 3. Running `reforge check subpkg` must detect tampering in discovered parent `reforge.toml`
    //    even when no files inside `subpkg/` were modified.
    let parent_out = binary()
        .current_dir(&*ws)
        .args(["check", "subpkg", "--output", "json"])
        .output()
        .unwrap();
    assert!(
        !parent_out.status.success(),
        "check subpkg must detect tampering in parent reforge.toml"
    );
    let parent_json: serde_json::Value = serde_json::from_slice(&parent_out.stdout).unwrap();
    let parent_msgs = finding_messages(&parent_json);
    assert!(
        parent_msgs.iter().any(|m| m.contains("reforge.toml")),
        "expected parent config_tampering finding: {parent_msgs:?}"
    );
}

#[test]
fn check_explicit_files_mode_avoids_preexisting_false_positives_in_git_and_non_git() {
    let cfg = r#"version = 2
[rules]
enable = ["reforge.codebase.large_file"]
[codebase]
churn = "off"
[architecture.ratchets]
forbid-new-cli-flags = true
[[suppressions]]
rule = "reforge.codebase.large_file"
path = "src/cli.rs"
reason = "preexisting suppression"
"#;
    let cli_rs = "pub struct Cli {\n    #[arg(long)]\n    pub existing_flag: bool,\n}\n";
    let test_py = "@pytest.mark.skip\ndef test_preexisting():\n    assert 1 == 1\n";

    // In a git repo: committed preexisting lines must NOT false-positive under --files.
    let git_ws = TestWorkspace::git_repo("files-no-fp-git");
    git_ws.write("reforge.toml", cfg);
    git_ws.write("src/cli.rs", cli_rs);
    git_ws.write("tests/test_pre.py", test_py);
    git_ws.commit_all("preexisting baseline");

    let (clean_out, clean_json) = git_ws.check_json(&[
        "--files",
        "reforge.toml",
        "--files",
        "src/cli.rs",
        "--files",
        "tests/test_pre.py",
    ]);
    assert!(
        clean_out.status.success(),
        "unmodified git-tracked files via --files must not false-positive: {clean_json}"
    );

    // Modifying src/cli.rs to add a NEW flag must STILL be caught via --files.
    git_ws.write(
        "src/cli.rs",
        "pub struct Cli {\n    #[arg(long)]\n    pub existing_flag: bool,\n    #[arg(long)]\n    pub newly_added_flag: bool,\n}\n",
    );
    let (added_out, added_json) = git_ws.check_json(&["--files", "src/cli.rs"]);
    assert!(
        !added_out.status.success(),
        "newly added CLI flag via --files in git repo must still be caught"
    );
    assert_eq!(added_json["finding_count"], 1);
    assert_eq!(added_json["findings"][0]["changed_locations"][0]["line"], 4);

    // Outside git: --files must not treat every preexisting line as newly added.
    let nogit_ws = TestWorkspace::new("files-no-fp-nogit");
    nogit_ws.write("reforge.toml", cfg);
    nogit_ws.write("src/cli.rs", cli_rs);
    nogit_ws.write("tests/test_pre.py", test_py);
    let (nogit_out, nogit_json) = nogit_ws.check_json(&[
        "--files",
        "reforge.toml",
        "--files",
        "src/cli.rs",
        "--files",
        "tests/test_pre.py",
    ]);
    assert!(
        nogit_out.status.success(),
        "non-git --files must not falsely trigger diff guards on preexisting lines: {nogit_json}"
    );
}

#[test]
fn check_test_weakening_catches_net_loss_vacuous_replacement_and_broad_patterns() {
    let ws = TestWorkspace::git_repo("test-weakening-regressions");
    ws.write(
        "tests/test_net.py",
        "def test_net():\n    assert a == 1\n    assert b == 2\n    assert c == 3\n",
    );
    ws.write(
        "tests/test_replace.rs",
        "#[test]\nfn checks() {\n    assert_eq!(compute(), 42);\n}\n",
    );
    ws.commit_all("baseline tests");

    // Delete 3 assertions and add 1 real assertion -> net loss 2.
    ws.write("tests/test_net.py", "def test_net():\n    assert d == 4\n");
    // Replace 1 real assertion with a vacuous assertion with message + add Java/Python vacuous checks.
    ws.write(
        "tests/test_replace.rs",
        "#[test]\nfn checks() {\n    assert!(true, \"placeholder\");\n}\n",
    );
    ws.write(
        "tests/test_broad.java",
        "class T { void t() { assertTrue(true); } }\n",
    );
    ws.write("tests/test_taut.py", "def test_t():\n    assert 1 == 1\n");

    let (out, parsed) = ws.check_json(&[]);
    assert!(!out.status.success());
    let messages = finding_messages(&parsed);
    assert!(
        messages.iter().any(|m| m.contains("net loss: 2")),
        "expected net assertion loss: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("replaces 1 real test assertion")),
        "expected vacuous replacement finding: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("tests/test_broad.java") && m.contains("tautological assertion")),
        "expected assertTrue(true) finding: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("tests/test_taut.py") && m.contains("tautological assertion")),
        "expected assert 1 == 1 finding: {messages:?}"
    );
}

#[test]
fn check_output_exposes_metadata_all_evidence_and_validates_clean_tree_baseline() {
    let ws = TestWorkspace::git_repo("check-metadata-evidence");
    ws.write(
        "reforge.toml",
        r#"version = 2
[rules]
enable = [
  "reforge.codebase.long_function",
  "reforge.codebase.complex_function",
  "reforge.codebase.redefined_name",
]
[codebase]
churn = "off"
max-function-lines = 3
max-function-complexity = 1
[[suppressions]]
rule = "reforge.codebase.redefined_name"
path = "src/suppressed.py"
reason = "intentional test suppression"
"#,
    );
    ws.write(
        "src/suppressed.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    ws.write("src/ok.py", "def ok():\n    return 1\n");
    ws.commit_all("baseline");

    let baseline_path = ws.join("baseline.json");
    let baseline = baseline_path.to_str().unwrap();
    let base_out = binary()
        .args([
            "analyze",
            ws.to_str().unwrap(),
            "--output",
            "json",
            "--reproducible",
            "--output-file",
            baseline,
        ])
        .output()
        .unwrap();
    assert!(base_out.status.success());

    // 1. Clean tree with mismatched config provenance must fail closed even when diff is empty.
    let (mismatch_out, mismatch_json) = ws.check_json(&[
        "--baseline",
        baseline,
        "--set",
        "codebase.max-file-lines=123",
    ]);
    assert!(
        !mismatch_out.status.success(),
        "empty diff must still validate baseline provenance: {mismatch_json}"
    );
    assert!(
        mismatch_json["unknown_baseline"]
            .as_array()
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|entry| entry["reason"] == "analysis_config_changed")
            }),
        "expected analysis_config_changed on empty diff: {mismatch_json}"
    );

    // 2. Clean tree with wrong producer baseline must fail validation.
    let mut bad_report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&baseline_path).unwrap()).unwrap();
    bad_report["producer"]["name"] = "reforge-scan.core".into();
    let bad_baseline = ws.write(
        "bad-baseline.json",
        &serde_json::to_string_pretty(&bad_report).unwrap(),
    );
    let wrong_prod = binary()
        .args([
            "check",
            ws.to_str().unwrap(),
            "--baseline",
            bad_baseline.to_str().unwrap(),
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(!wrong_prod.status.success());
    assert!(
        String::from_utf8_lossy(&wrong_prod.stderr).contains("baseline producer does not match")
    );

    // 3. Aggregated issue (long_function + complex_function on same function) must emit BOTH
    //    evidence items, and JSON/human output must expose coverage, provenance, suppression.
    ws.write(
        "src/multi.py",
        "def busy(a, b):\n    if a:\n        if b:\n            return 1\n    return 0\n",
    );
    ws.write("src/broken.py", "def broken(:\n");

    let (json_out, parsed) = ws.check_json(&[]);
    assert!(!json_out.status.success());
    let rules: Vec<&str> = parsed["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["rule"].as_str())
        .collect();
    assert!(
        rules.contains(&"reforge.codebase.long_function")
            && rules.contains(&"reforge.codebase.complex_function"),
        "expected BOTH aggregated evidence rules in findings: {rules:?}"
    );
    assert_eq!(parsed["coverage"]["codebase"]["status"], "partial");
    assert!(parsed["provenance"]["scope_digest"].as_str().is_some());
    assert_eq!(parsed["suppression"]["evidence_count"], 1);

    let human = binary()
        .args(["check", ws.to_str().unwrap(), "--output", "human"])
        .output()
        .unwrap();
    let human_stdout = String::from_utf8(human.stdout).unwrap();
    assert!(
        human_stdout.contains("Coverage notice:"),
        "expected coverage notice in human output:\n{human_stdout}"
    );
    assert!(
        human_stdout.contains("parse_failure"),
        "expected parse_failure limitation in human output:\n{human_stdout}"
    );
    assert!(
        human_stdout.contains("Suppressions active: 1"),
        "expected suppression notice in human output:\n{human_stdout}"
    );
}

#[test]
fn check_ignore_path_appends_to_config_ignore_paths_and_emits_canonical_families() {
    let ws = TestWorkspace::git_repo("ignore-path-append-and-families");
    ws.write(
        "reforge.toml",
        r#"version = 2
[scope]
ignore-paths = ["vendor/**", "tests/vendor/**"]
[rules]
enable = ["reforge.codebase.large_file"]
[codebase]
churn = "off"
[architecture.ratchets]
forbid-new-cli-flags = true
"#,
    );
    ws.write("src/app.rs", "pub fn ok() {}\n");
    ws.write("vendor/legacy.rs", "pub fn vendor_ok() {}\n");
    ws.write("generated/cli.rs", "pub fn gen_ok() {}\n");
    ws.write(
        "tests/vendor/test_v.py",
        "def test_v():\n    assert x == 1\n",
    );
    ws.write(
        "tests/generated/test_g.py",
        "def test_g():\n    assert y == 1\n",
    );
    ws.write("tests/test_real.py", "def test_r():\n    assert z == 1\n");
    ws.commit_all("baseline");

    // Violations in config-ignored paths (vendor/**, tests/vendor/**) AND CLI-ignored paths
    // (generated/**, tests/generated/**) must BOTH be skipped when passing --ignore-path.
    ws.write(
        "vendor/legacy.rs",
        "pub struct V {\n    #[arg(long)]\n    pub flag: bool,\n}\n",
    );
    ws.write(
        "generated/cli.rs",
        "pub struct G {\n    #[arg(long)]\n    pub flag: bool,\n}\n",
    );
    ws.write(
        "tests/vendor/test_v.py",
        "@pytest.mark.skip\ndef test_v():\n    assert 1 == 1\n",
    );
    ws.write(
        "tests/generated/test_g.py",
        "@pytest.mark.skip\ndef test_g():\n    assert 1 == 1\n",
    );

    let (clean_out, clean_json) = ws.check_json(&[
        "--ignore-path",
        "generated/**",
        "--ignore-path",
        "tests/generated/**",
    ]);
    assert!(
        clean_out.status.success(),
        "--ignore-path must append to (not replace) reforge.toml scope.ignore-paths: {clean_json}"
    );

    // Violations in non-ignored files must fire with canonical check-local families.
    ws.write(
        "src/app.rs",
        "pub struct A {\n    #[arg(long)]\n    pub added_flag: bool,\n}\n",
    );
    ws.write(
        "tests/test_real.py",
        "@pytest.mark.skip\ndef test_r():\n    assert z == 1\n",
    );

    let (fail_out, fail_json) = ws.check_json(&[
        "--ignore-path",
        "generated/**",
        "--ignore-path",
        "tests/generated/**",
    ]);
    assert!(!fail_out.status.success());
    let findings = fail_json["findings"].as_array().unwrap();
    let ratchet = findings
        .iter()
        .find(|f| f["rule"] == "reforge.architecture.surface_ratchet")
        .expect("expected surface_ratchet finding on src/app.rs");
    assert_eq!(ratchet["family"], "reforge.check.boundary_integrity");

    let guard = findings
        .iter()
        .find(|f| f["rule"] == "reforge.anti_gaming.test_weakening")
        .expect("expected test_weakening finding on tests/test_real.py");
    assert_eq!(guard["family"], "reforge.check.anti_gaming");
}
