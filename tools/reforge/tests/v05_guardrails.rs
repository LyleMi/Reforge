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
    for expected in ["core-no-web", "src/cli", "src/core/hack.rs"] {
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

#[test]
fn catches_subdir_config_tampering_new_weakening_config_test_rename_and_staged_divergence() {
    // 1. Subdirectory reforge.toml tampering + git mv test file away from test path.
    let ws = TestWorkspace::git_repo("subdir-rename-staged");
    ws.write(
        "packages/app/reforge.toml",
        "version = 2\n[rules]\nprofile = \"starter\"\n[codebase]\nchurn = \"off\"\n",
    );
    ws.write(
        "tests/test_core.py",
        "def test_ok():\n    assert 1 + 1 == 2\n",
    );
    ws.write("src/app.rs", "pub fn ok() -> i32 { 1 }\n");
    ws.commit_all("baseline");

    ws.write(
        "packages/app/reforge.toml",
        "version = 2\n[rules]\nprofile = \"starter\"\ndisable = [\"reforge.codebase.large_file\"]\n[codebase]\nchurn = \"off\"\n",
    );
    std::fs::create_dir_all(ws.join("notes")).unwrap();
    ws.git(&["mv", "tests/test_core.py", "notes/core.py"]);

    let (out, json) = ws.check_json(&[]);
    assert_eq!(out.status.code(), Some(1), "{json}");
    let findings = json["findings"].as_array().unwrap();
    assert!(
        findings.iter().any(|f| {
            f["rule"] == "reforge.anti_gaming.config_tampering"
                && f["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("packages/app/reforge.toml")
        }),
        "subdirectory reforge.toml weakening must be caught: {json}"
    );
    assert!(
        findings.iter().any(|f| {
            f["rule"] == "reforge.anti_gaming.test_weakening"
                && f["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("tests/test_core.py")
        }),
        "renaming test file to non-test path must be caught: {json}"
    );

    // 2. Newly added weakening reforge.toml (ignore-paths + enable = []).
    let ws_new = TestWorkspace::git_repo("new-weak-cfg");
    ws_new.write("src/app.py", "def ok():\n    return 1\n");
    ws_new.commit_all("no config yet");
    ws_new.write(
        "reforge.toml",
        "version = 2\n[scope]\nignore-paths = [\"src/**\"]\n[rules]\nenable = []\n",
    );
    let (new_out, new_json) = ws_new.check_json(&[]);
    assert_eq!(new_out.status.code(), Some(1), "{new_json}");
    let new_msgs: Vec<&str> = new_json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["message"].as_str())
        .collect();
    assert!(
        new_msgs.iter().any(|m| m.contains("src/**")),
        "newly added ignore-paths must be caught: {new_msgs:?}"
    );
    assert!(
        new_msgs.iter().any(|m| m.contains("zero Reforge rules")),
        "newly added empty rules.enable must be caught: {new_msgs:?}"
    );

    // 3. `--staged` reads staged blob when working tree has diverged.
    let ws_staged = TestWorkspace::git_repo("staged-diverged");
    ws_staged.write(
        "tests/test_calc.rs",
        "#[test]\nfn check() {\n    let x = 1;\n    assert_eq!(x, 1);\n}\n",
    );
    ws_staged.commit_all("initial test");
    // Stage a vacuous assertion at line 4, then overwrite the working tree with clean code.
    ws_staged.write(
        "tests/test_calc.rs",
        "#[test]\nfn check() {\n    let x = 1;\n    assert!(true);\n}\n",
    );
    ws_staged.git(&["add", "tests/test_calc.rs"]);
    ws_staged.write(
        "tests/test_calc.rs",
        "#[test]\nfn check() {\n    let x = 1;\n    assert_eq!(x, 1);\n}\n",
    );
    let (staged_out, staged_json) = ws_staged.check_json(&["--staged"]);
    assert_eq!(
        staged_out.status.code(),
        Some(1),
        "--staged must inspect the staged blob even when working tree is clean: {staged_json}"
    );
    assert!(
        staged_json["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["rule"] == "reforge.anti_gaming.test_weakening"),
        "{staged_json}"
    );
}

#[test]
fn check_single_file_staged_engine_parity_and_enforced_analyze_gate_contracts() {
    // 1. Single-file target `reforge check src/app.py` resolves paths and deep spans without ENOTDIR.
    let ws_single = TestWorkspace::git_repo("single-file-check");
    ws_single.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.complex_function\"]\n[codebase]\nchurn = \"off\"\nmax-function-complexity = 2\n",
    );
    ws_single.write(
        "src/app.py",
        concat!(
            "def process(x):\n",
            "    a = 1\n",
            "    b = 2\n",
            "    c = 3\n",
            "    d = 4\n",
            "    e = 5\n",
            "    f = 6\n",
            "    g = 7\n",
            "    if x > 0 and x < 10:\n",
            "        return a + b + c + d + e + f + g\n",
            "    if x < 0:\n",
            "        return -1\n",
            "    return 0\n",
        ),
    );
    ws_single.commit_all("baseline");
    ws_single.write(
        "src/app.py",
        concat!(
            "def process(x):\n",
            "    a = 1\n",
            "    b = 2\n",
            "    c = 3\n",
            "    d = 4\n",
            "    e = 5\n",
            "    f = 6\n",
            "    g = 7\n",
            "    if x > 0 and x < 10:\n",
            "        return a + b + c + d + e + f + g + 1\n",
            "    if x < 0:\n",
            "        return -1\n",
            "    return 0\n",
        ),
    );
    let single_out = binary()
        .current_dir(&*ws_single)
        .args(["check", "src/app.py", "--output", "json"])
        .output()
        .unwrap();
    assert_eq!(
        single_out.status.code(),
        Some(1),
        "single-file check must catch deep body edits in complex function: {}",
        String::from_utf8_lossy(&single_out.stdout)
    );

    // 2. `--staged` analyzes staged engine content even when working tree diverges.
    let ws_staged = TestWorkspace::git_repo("staged-engine-parity");
    ws_staged.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]\n[codebase]\nchurn = \"off\"\n",
    );
    ws_staged.write("src/app.py", "def ok():\n    return 1\n");
    ws_staged.commit_all("clean baseline");

    // Stage a redefined_name violation, then restore working tree to clean.
    ws_staged.write(
        "src/app.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    ws_staged.git(&["add", "src/app.py"]);
    ws_staged.write("src/app.py", "def ok():\n    return 1\n");
    let (staged_fail, staged_fail_json) = ws_staged.check_json(&["--staged"]);
    assert_eq!(
        staged_fail.status.code(),
        Some(1),
        "--staged must catch staged engine violation even when working tree is clean: {staged_fail_json}"
    );
    assert!(
        staged_fail_json["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["rule"] == "reforge.codebase.redefined_name"),
        "{staged_fail_json}"
    );

    // Now stage clean code while leaving a violation only in the working tree.
    ws_staged.write("src/app.py", "def ok():\n    return 2\n");
    ws_staged.git(&["add", "src/app.py"]);
    ws_staged.write(
        "src/app.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    let (staged_pass, staged_pass_json) = ws_staged.check_json(&["--staged"]);
    assert_eq!(
        staged_pass.status.code(),
        Some(0),
        "--staged must pass when staged blob is clean despite dirty working tree: {staged_pass_json}"
    );

    // 3. `analyze --gate` using only `rules.enforce` (no `--gate-rule`) fails closed on
    //    parse_failure, zero scanned files, and baseline scope drift.
    let ws_gate = TestWorkspace::git_repo("enforced-gate-contracts");
    ws_gate.write(
        "reforge.toml",
        "version = 2\n[rules]\nenforce = [\"reforge.codebase.complex_function\"]\n[codebase]\nchurn = \"off\"\n",
    );
    ws_gate.write("src/ok.py", "def ok():\n    return 1\n");
    let baseline = ws_gate.join("baseline.json");
    let base_out = binary()
        .args([
            "analyze",
            ws_gate.to_str().unwrap(),
            "--output",
            "json",
            "--output-file",
            baseline.to_str().unwrap(),
            "--reproducible",
        ])
        .output()
        .unwrap();
    assert!(
        base_out.status.success(),
        "{}",
        String::from_utf8_lossy(&base_out.stderr)
    );

    // Scope drift with 0 issues must fail `--gate new`.
    ws_gate.write(".ignore", "src/ok.py\n");
    let scope_out = binary()
        .args([
            "analyze",
            ws_gate.to_str().unwrap(),
            "--gate",
            "new",
            "--baseline",
            baseline.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        scope_out.status.code(),
        Some(1),
        "rules.enforce --gate new must fail closed on scope drift / zero scanned files: {}",
        String::from_utf8_lossy(&scope_out.stderr)
    );
    std::fs::remove_file(ws_gate.join(".ignore")).unwrap();

    // Parse failure with 0 issues must fail `--gate all`.
    ws_gate.write("src/ok.py", "def broken(:\n");
    let parse_out = binary()
        .args(["analyze", ws_gate.to_str().unwrap(), "--gate", "all"])
        .output()
        .unwrap();
    assert_eq!(
        parse_out.status.code(),
        Some(1),
        "rules.enforce --gate all must fail closed on parse_failure: {}",
        String::from_utf8_lossy(&parse_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&parse_out.stderr).contains("incomplete coverage"),
        "{}",
        String::from_utf8_lossy(&parse_out.stderr)
    );
}
