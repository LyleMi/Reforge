mod common;

use common::{TestWorkspace, binary, finding_messages};

#[test]
fn deleted_reforge_toml_is_blocked_across_working_tree_staged_diff_and_files_modes() {
    let ws = TestWorkspace::git_repo("deleted-config");
    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.large_file\"]\n[codebase]\nchurn = \"off\"\n",
    );
    ws.write("src/app.py", "def ok():\n    return 1\n");
    ws.commit_all("baseline with config");

    // 1. Working-tree deletion (`rm reforge.toml`) must fail closed with exit code 1.
    std::fs::remove_file(ws.join("reforge.toml")).unwrap();
    let (wt_out, wt_json) = ws.check_json(&[]);
    assert_eq!(
        wt_out.status.code(),
        Some(1),
        "stderr={}",
        String::from_utf8_lossy(&wt_out.stderr)
    );
    let wt_msgs = finding_messages(&wt_json);
    assert!(
        wt_msgs.iter().any(|m| m.contains("deletes `reforge.toml`")),
        "expected config_deleted finding in working tree: {wt_msgs:?}"
    );
    assert!(wt_json.get("config_changes_allowed").is_none());

    // 2. `--files src/app.py` (without mentioning reforge.toml) must STILL catch deleted reforge.toml.
    let (files_out, files_json) = ws.check_json(&["--files", "src/app.py"]);
    assert_eq!(files_out.status.code(), Some(1));
    assert!(
        finding_messages(&files_json)
            .iter()
            .any(|m| m.contains("deletes `reforge.toml`")),
        "--files must catch deleted reforge.toml: {files_json}"
    );

    // 3. `--allow-config-changes` allows deletion AND visibly records audit flag in JSON and human output.
    let (allow_out, allow_json) = ws.check_json(&["--allow-config-changes"]);
    assert_eq!(
        allow_out.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&allow_out.stderr)
    );
    assert_eq!(allow_json["config_changes_allowed"], true);

    let human_allow = binary()
        .args([
            "check",
            ws.to_str().unwrap(),
            "--allow-config-changes",
            "--output",
            "human",
        ])
        .output()
        .unwrap();
    assert_eq!(human_allow.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&human_allow.stdout).contains("--allow-config-changes is active"),
        "human output must audit --allow-config-changes: {}",
        String::from_utf8_lossy(&human_allow.stdout)
    );

    // 4. Staged deletion (`git rm reforge.toml`) must fail closed under `--staged`.
    ws.git(&["rm", "-q", "reforge.toml"]);
    let (staged_out, staged_json) = ws.check_json(&["--staged"]);
    assert_eq!(staged_out.status.code(), Some(1));
    assert!(
        finding_messages(&staged_json)
            .iter()
            .any(|m| m.contains("deletes `reforge.toml`")),
        "staged deletion must fire config_deleted: {staged_json}"
    );

    // 5. Committed deletion must fail closed under `--diff HEAD~1`.
    ws.git(&["commit", "-q", "-m", "delete config"]);
    let (diff_out, diff_json) = ws.check_json(&["--diff", "HEAD~1"]);
    assert_eq!(diff_out.status.code(), Some(1));
    assert!(
        finding_messages(&diff_json)
            .iter()
            .any(|m| m.contains("deletes `reforge.toml`")),
        "--diff HEAD~1 deletion must fire config_deleted: {diff_json}"
    );
}

#[test]
fn in_place_contract_gutting_files_mode_and_pure_rename_onto_config_are_blocked() {
    let ws = TestWorkspace::git_repo("gutted-contract");
    let strong_cfg = r#"version = 2
[rules]
enable = ["reforge.codebase.architecture_contract"]
[codebase]
churn = "off"

[[architecture.layers]]
name = "core-no-web"
from = ["src/core/**"]
forbid-import = ["src/web", "src/cli"]
exempt = []

[[dataflow.policies]]
name = "http-client"
language = "rust"
protected-paths = ["src/app/**"]
adapter-paths = ["src/adapters/**"]
exempt-paths = []
[[dataflow.policies.sinks]]
path = "src/transport.rs"
symbol = "crate::transport::send"
[[dataflow.policies.sinks]]
path = "src/transport.rs"
symbol = "crate::transport::send_raw"
"#;
    let gutted_cfg = r#"version = 2
[rules]
enable = ["reforge.codebase.architecture_contract"]
[codebase]
churn = "off"

[[architecture.layers]]
name = "core-no-web"
from = ["src/core/**"]
forbid-import = ["src/web"]
exempt = ["src/core/hack.rs"]

[[dataflow.policies]]
name = "http-client"
language = "rust"
protected-paths = ["src/app/**"]
adapter-paths = ["src/adapters/**"]
exempt-paths = ["src/app/bypass.rs"]
[[dataflow.policies.sinks]]
path = "src/transport.rs"
symbol = "crate::transport::send"
"#;
    ws.write("reforge.toml", strong_cfg);
    ws.write("configs/weaker.toml", gutted_cfg);
    ws.write("src/app.py", "def ok():\n    return 1\n");
    ws.commit_all("baseline");

    // 1. Gut contracts in place while keeping identical `name` fields; run `--files src/app.py`.
    ws.write("reforge.toml", gutted_cfg);
    let (files_out, files_json) = ws.check_json(&["--files", "src/app.py"]);
    assert_eq!(files_out.status.code(), Some(1));
    let msgs = finding_messages(&files_json);
    for expected in [
        "core-no-web",
        "src/cli",
        "src/core/hack.rs",
        "http-client",
        "src/app/bypass.rs",
        "crate::transport::send_raw",
    ] {
        assert!(
            msgs.iter().any(|m| m.contains(expected)),
            "expected gutted contract `{expected}` via --files: {msgs:?}"
        );
    }

    // 2. Pure rename (`git mv -f configs/weaker.toml reforge.toml`, 100% similarity, no hunks) must fail closed.
    ws.git(&["checkout", "--", "reforge.toml"]);
    ws.git(&["mv", "-f", "configs/weaker.toml", "reforge.toml"]);
    let (rename_out, rename_json) = ws.check_json(&["--staged"]);
    assert_eq!(
        rename_out.status.code(),
        Some(1),
        "pure rename onto reforge.toml must fail closed: {rename_json}"
    );
    assert!(
        finding_messages(&rename_json)
            .iter()
            .any(|m| m.contains("weakens")),
        "expected contract_weakened on pure rename: {rename_json}"
    );
}

#[test]
fn deleted_test_file_and_multiline_vacuous_rust_cfg_test_are_blocked() {
    let ws = TestWorkspace::git_repo("test-weakening-bypasses");
    ws.write(
        "tests/test_foo.py",
        "def test_real():\n    assert 2 + 2 == 4\n    assert 3 + 3 == 6\n",
    );
    ws.write(
        "src/lib.rs",
        r#"pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_numbers() {
        assert_eq!(add(1, 2), 3);
    }
}
"#,
    );
    ws.write(
        "tests/test_cond.py",
        "def test_ok():\n    assert 1 + 1 == 2\n",
    );
    ws.commit_all("baseline tests");

    // 1. Delete entire test file (`git rm tests/test_foo.py`).
    ws.git(&["rm", "-q", "tests/test_foo.py"]);

    // 2. Replace real assertion inside inline Rust `#[cfg(test)]` with multi-line `assert!(\n true\n);`.
    ws.write(
        "src/lib.rs",
        r#"pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_numbers() {
        assert!(
            true
        );
    }
}
"#,
    );

    // 3. Legitimate `@pytest.mark.skipif` must NOT false-positive, while `@Disabled` / `[Fact(Skip =` / `#[cfg(any())]` MUST fire.
    ws.write(
        "tests/test_cond.py",
        "import sys\n@pytest.mark.skipif(sys.platform == 'win32', reason='POSIX')\ndef test_ok():\n    assert 1 + 1 == 2\n",
    );
    ws.write(
        "src/FooTest.java",
        "class FooTest {\n    @Disabled(\"later\")\n    void t() {}\n}\n",
    );
    ws.write(
        "src/FooTests.cs",
        "class FooTests {\n    [Fact(Skip = \"flaky\")]\n    void T() {}\n}\n",
    );
    ws.write(
        "src/tests.rs",
        "#[cfg(any())]\n#[test]\nfn disabled_test() { assert_eq!(1, 2); }\n",
    );

    let (out, json) = ws.check_json(&[]);
    assert_eq!(out.status.code(), Some(1));
    let msgs = finding_messages(&json);

    assert!(
        msgs.iter()
            .any(|m| m.contains("deletes test file tests/test_foo.py")),
        "expected test_file_deleted for git rm tests/test_foo.py: {msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("src/lib.rs") && m.contains("tautological assertion")),
        "expected multi-line vacuous assert in src/lib.rs #[cfg(test)]: {msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("src/lib.rs") && m.contains("replaces 1 real test assertion")),
        "multi-line assert!(true) must NOT count as added.real: {msgs:?}"
    );
    assert!(
        !msgs.iter().any(|m| m.contains("tests/test_cond.py")),
        "@pytest.mark.skipif must NOT false-positive: {msgs:?}"
    );
    for path in ["src/FooTest.java", "src/FooTests.cs", "src/tests.rs"] {
        assert!(
            msgs.iter()
                .any(|m| m.contains(path) && m.contains("skipped/ignored test directive")),
            "expected skip finding in {path}: {msgs:?}"
        );
    }
}

#[test]
fn diff_flag_injection_is_rejected_with_exit_code_two_and_writes_no_file() {
    let ws = TestWorkspace::git_repo("diff-injection");
    ws.write("src/app.py", "def ok():\n    return 1\n");
    ws.commit_all("initial");

    let evil = ws.join("pwned.txt");
    let evil_arg = format!("--output={}", evil.display());
    let output = binary()
        .args(["check", ws.to_str().unwrap(), &format!("--diff={evil_arg}")])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(2),
        "flag injection must fail with exit code 2, stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !evil.exists(),
        "git --output flag injection must NEVER create files"
    );
}

#[test]
fn non_loc_symbol_finding_deep_inside_function_body_is_not_dropped() {
    let ws = TestWorkspace::git_repo("deep-complex");
    ws.write(
        "reforge.toml",
        r#"version = 2
[rules]
enable = ["reforge.codebase.complex_function"]
[codebase]
churn = "off"
max-function-complexity = 3
"#,
    );
    let mut base = String::from("def process(a, b, c, d):\n");
    for i in 0..20 {
        base.push_str(&format!("    step_{i} = a + {i}\n"));
    }
    base.push_str("    return step_19\n");
    ws.write("src/app.py", &base);
    ws.commit_all("baseline simple function");

    // Edit deep inside the function body (lines 22+, far from def at line 1).
    let mut edited = base.replace("    return step_19\n", "");
    edited.push_str(
        "    if a and b:\n        if c:\n            if d:\n                return 1\n    return step_19\n",
    );
    ws.write("src/app.py", &edited);

    let (out, json) = ws.check_json(&[]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "deep edit inside complex_function must NOT be skipped as preexisting: {json}"
    );
    assert!(
        json["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["rule"] == "reforge.codebase.complex_function"),
        "expected complex_function finding: {json}"
    );
}

#[test]
fn unborn_repo_unstaged_edits_are_checked() {
    let ws = TestWorkspace::git_repo("unborn-unstaged");
    ws.write("src/app.py", "def ok():\n    return 1\n");
    ws.git(&["add", "src/app.py"]);

    // Modify staged file WITHOUT committing HEAD.
    ws.write(
        "src/app.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    let (out, json) = ws.check_json(&["--rule", "reforge.codebase.redefined_name"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "unborn unstaged edit must fail: {json}"
    );
    assert_eq!(json["finding_count"], 1);
}

#[test]
fn exit_codes_distinguish_findings_one_from_config_io_usage_two() {
    let ws = TestWorkspace::git_repo("exit-codes");
    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]\n[codebase]\nchurn = \"off\"\n",
    );
    ws.write("src/ok.py", "def ok():\n    return 1\n");
    ws.commit_all("clean");

    // Clean check -> exit 0.
    let (clean_out, _) = ws.check_json(&[]);
    assert_eq!(clean_out.status.code(), Some(0));

    // Findings in check -> exit 1.
    ws.write(
        "src/bad.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    let (fail_out, _) = ws.check_json(&[]);
    assert_eq!(fail_out.status.code(), Some(1));

    // Analyze gate failure -> exit 1.
    let gate_fail = binary()
        .args([
            "analyze",
            ws.to_str().unwrap(),
            "--gate",
            "all",
            "--gate-rule",
            "reforge.codebase.redefined_name",
        ])
        .output()
        .unwrap();
    assert_eq!(gate_fail.status.code(), Some(1));

    // Analyze `--gate all` with ZERO enforceable rules -> exit 2.
    let empty_gate = binary()
        .args(["analyze", ws.to_str().unwrap(), "--gate", "all"])
        .output()
        .unwrap();
    assert_eq!(
        empty_gate.status.code(),
        Some(2),
        "empty --gate must fail with exit 2: {}",
        String::from_utf8_lossy(&empty_gate.stderr)
    );
    assert!(
        String::from_utf8_lossy(&empty_gate.stderr).contains("zero enforceable rules"),
        "{}",
        String::from_utf8_lossy(&empty_gate.stderr)
    );

    // Malformed `--set` -> exit 2.
    let bad_set = binary()
        .args([
            "analyze",
            ws.to_str().unwrap(),
            "--set",
            "rules.enable=[unclosed",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_set.status.code(), Some(2));

    // Missing path -> exit 2.
    let missing = binary()
        .args(["analyze", ws.join("does-not-exist").to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(2));

    // Broken reforge.toml -> exit 2.
    ws.write("reforge.toml", "version = 2\n[broken\n");
    let broken_cfg = binary()
        .args(["check", ws.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(broken_cfg.status.code(), Some(2));
}
