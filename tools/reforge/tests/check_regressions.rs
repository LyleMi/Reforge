mod common;

use common::{binary, commit_all, git, init_git, temp_dir};

#[test]
fn check_baseline_skips_matching_preexisting_catches_new_and_fails_closed_on_mismatch() {
    let root = temp_dir("baseline-mode");
    init_git(&root);
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]\n[codebase]\nchurn = \"auto\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("a.py"),
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    )
    .unwrap();
    commit_all(&root, "baseline with preexisting issue");

    let baseline_path = root.join("baseline.json");
    let base_out = binary()
        .args([
            "analyze",
            root.to_str().unwrap(),
            "--output",
            "json",
            "--reproducible",
            "--output-file",
            baseline_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        base_out.status.success(),
        "baseline capture failed: {}",
        String::from_utf8_lossy(&base_out.stderr)
    );

    // Touch a.py without introducing a new issue; matching baseline must skip preexisting.
    std::fs::write(
        root.join("a.py"),
        "# harmless comment\ndef dup():\n    return 1\n\ndef dup():\n    return 2\n",
    )
    .unwrap();
    let unchanged_out = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--baseline",
            baseline_path.to_str().unwrap(),
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        unchanged_out.status.success(),
        "matching baseline should pass: stdout={} stderr={}",
        String::from_utf8_lossy(&unchanged_out.stdout),
        String::from_utf8_lossy(&unchanged_out.stderr)
    );
    let unchanged_json: serde_json::Value = serde_json::from_slice(&unchanged_out.stdout).unwrap();
    assert_eq!(unchanged_json["status"], "pass");
    assert_eq!(unchanged_json["finding_count"], 0);
    assert_eq!(unchanged_json["skipped_preexisting"], 1);
    assert!(unchanged_json.get("unknown_baseline").is_none());

    // Add a genuinely new issue in b.py; baseline check must flag only b.py.
    std::fs::write(
        root.join("b.py"),
        "def fresh():\n    return 1\n\ndef fresh():\n    return 2\n",
    )
    .unwrap();
    let new_out = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--baseline",
            baseline_path.to_str().unwrap(),
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(!new_out.status.success(), "new issue must fail check");
    let new_json: serde_json::Value = serde_json::from_slice(&new_out.stdout).unwrap();
    assert_eq!(new_json["status"], "fail");
    assert_eq!(new_json["finding_count"], 1);
    assert_eq!(
        new_json["findings"][0]["changed_locations"][0]["path"],
        "b.py"
    );

    // Override config so baseline provenance no longer matches; check must fail closed.
    let mismatch_out = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--baseline",
            baseline_path.to_str().unwrap(),
            "--set",
            "codebase.max-file-lines=123",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        !mismatch_out.status.success(),
        "mismatched baseline provenance must fail closed"
    );
    let mismatch_json: serde_json::Value = serde_json::from_slice(&mismatch_out.stdout).unwrap();
    assert_eq!(mismatch_json["status"], "fail");
    let unknowns = mismatch_json["unknown_baseline"].as_array().unwrap();
    assert!(
        unknowns
            .iter()
            .any(|entry| entry["reason"] == "analysis_config_changed"),
        "expected analysis_config_changed in {unknowns:?}"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn check_staged_diff_ref_and_subpackage_explicit_files() {
    let root = temp_dir("git-modes");
    init_git(&root);
    std::fs::create_dir_all(root.join("subpkg")).unwrap();
    std::fs::write(root.join("subpkg/app.py"), "def ok():\n    return 1\n").unwrap();
    commit_all(&root, "clean initial");

    std::fs::write(
        root.join("subpkg/app.py"),
        "def bad():\n    return 1\n\ndef bad():\n    return 2\n",
    )
    .unwrap();
    commit_all(&root, "introduce redefined_name");

    // --diff HEAD~1 catches committed regression.
    let diff_out = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--diff",
            "HEAD~1",
            "--rule",
            "reforge.codebase.redefined_name",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(!diff_out.status.success());
    let diff_json: serde_json::Value = serde_json::from_slice(&diff_out.stdout).unwrap();
    assert_eq!(diff_json["scope"], "diff:HEAD~1");
    assert_eq!(diff_json["finding_count"], 1);

    // Stage one broken file and leave another broken file unstaged.
    std::fs::write(
        root.join("subpkg/staged.py"),
        "def s():\n    return 1\n\ndef s():\n    return 2\n",
    )
    .unwrap();
    git(&root, &["add", "subpkg/staged.py"]);
    std::fs::write(
        root.join("subpkg/unstaged.py"),
        "def u():\n    return 1\n\ndef u():\n    return 2\n",
    )
    .unwrap();

    let staged_out = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--staged",
            "--rule",
            "reforge.codebase.redefined_name",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(!staged_out.status.success());
    let staged_json: serde_json::Value = serde_json::from_slice(&staged_out.stdout).unwrap();
    assert_eq!(staged_json["scope"], "staged");
    assert_eq!(
        staged_json["changed_files"],
        serde_json::json!(["subpkg/staged.py"])
    );
    assert_eq!(staged_json["finding_count"], 1);

    // Explicit --files path relative to cwd when target is subpkg must normalize cleanly.
    let subpkg_out = binary()
        .current_dir(&root)
        .args([
            "check",
            "subpkg",
            "--files",
            "subpkg/unstaged.py",
            "--rule",
            "reforge.codebase.redefined_name",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(!subpkg_out.status.success());
    let subpkg_json: serde_json::Value = serde_json::from_slice(&subpkg_out.stdout).unwrap();
    assert_eq!(
        subpkg_json["changed_files"],
        serde_json::json!(["unstaged.py"])
    );
    assert_eq!(subpkg_json["finding_count"], 1);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn check_surface_ratchets_catch_rust_arg_skip_tests_docs_ignored_and_respect_rule_filter() {
    let root = temp_dir("surface-ratchets");
    init_git(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("tests")).unwrap();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::create_dir_all(root.join("vendor")).unwrap();
    std::fs::write(
        root.join("reforge.toml"),
        r#"version = 2
[scope]
ignore-paths = ["vendor/**"]
[codebase]
churn = "off"
[architecture.ratchets]
forbid-new-cli-flags = true
forbid-new-env-vars = true
forbid-new-compat-branches = true
"#,
    )
    .unwrap();
    std::fs::write(root.join("src/cli.rs"), "pub struct Cli {}\n").unwrap();
    commit_all(&root, "clean baseline");

    std::fs::write(
        root.join("src/cli.rs"),
        "pub struct Cli {\n    #[arg(long)]\n    pub secret_knob: bool,\n}\n",
    )
    .unwrap();
    std::fs::write(
        root.join("tests/test_cli.py"),
        "import os\ndef test_knob():\n    p.add_argument('--test-only')\n    return os.getenv('TEST_KEY')\n",
    )
    .unwrap();
    std::fs::write(
        root.join("docs/guide.md"),
        "Example:\n`p.add_argument('--doc-flag')`\n`os.getenv('DOC_KEY')`\n",
    )
    .unwrap();
    std::fs::write(
        root.join("vendor/third_party.py"),
        "p.add_argument('--vendor-flag')\n",
    )
    .unwrap();
    std::fs::write(root.join("src/positional.py"), "p.add_argument('input')\n").unwrap();

    let out = binary()
        .args(["check", root.to_str().unwrap(), "--output", "json"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "Rust #[arg(long)] must trip ratchet");
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let findings = parsed["findings"].as_array().unwrap();
    assert_eq!(
        findings.len(),
        1,
        "expected only src/cli.rs finding, got {findings:?}"
    );
    assert_eq!(findings[0]["changed_locations"][0]["path"], "src/cli.rs");
    assert_eq!(findings[0]["rule"], "reforge.architecture.surface_ratchet");

    let files_out = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--files",
            "src/cli.rs",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        !files_out.status.success(),
        "explicit --files mode must still enforce surface ratchets"
    );
    let files_json: serde_json::Value = serde_json::from_slice(&files_out.stdout).unwrap();
    assert_eq!(
        files_json["findings"][0]["rule"],
        "reforge.architecture.surface_ratchet"
    );

    // Explicit unrelated --rule must not run surface ratchets.
    let filtered_out = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--rule",
            "reforge.codebase.large_file",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        filtered_out.status.success(),
        "unrelated --rule should skip surface ratchets: {}",
        String::from_utf8_lossy(&filtered_out.stdout)
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn check_clean_tree_still_validates_rules_and_baseline() {
    let root = temp_dir("empty-diff-validation");
    init_git(&root);
    std::fs::write(root.join("app.py"), "def ok():\n    return 1\n").unwrap();
    commit_all(&root, "initial");

    let unknown_rule = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--rule",
            "reforge.codebase.not_a_rule",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        !unknown_rule.status.success(),
        "clean tree must still reject unknown --rule"
    );
    assert!(
        String::from_utf8_lossy(&unknown_rule.stderr).contains("unknown rule"),
        "{}",
        String::from_utf8_lossy(&unknown_rule.stderr)
    );

    let missing_baseline = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--baseline",
            root.join("missing-baseline.json").to_str().unwrap(),
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        !missing_baseline.status.success(),
        "clean tree must still reject a missing baseline"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn check_selects_surface_ratchet_rule_by_id() {
    let root = temp_dir("surface-ratchet-id");
    init_git(&root);
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[codebase]\nchurn = \"off\"\n[architecture.ratchets]\nforbid-new-cli-flags = true\n",
    )
    .unwrap();
    std::fs::write(root.join("cli.py"), "def ok():\n    return 1\n").unwrap();
    commit_all(&root, "baseline");
    std::fs::write(root.join("cli.py"), "p.add_argument('--new-flag')\n").unwrap();

    let out = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--rule",
            "reforge.architecture.surface_ratchet",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "ratchet rule ID must be accepted and fail on a new flag: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        parsed["findings"][0]["rule"],
        "reforge.architecture.surface_ratchet"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn check_explicit_files_normalizes_missing_subpath_and_rejects_outside_root() {
    let root = temp_dir("explicit-paths");
    std::fs::create_dir_all(root.join("subpkg")).unwrap();
    std::fs::write(root.join("subpkg/existing.py"), "def ok():\n    return 1\n").unwrap();

    let out = binary()
        .current_dir(&root)
        .args([
            "check",
            "subpkg",
            "--files",
            "subpkg/new.py",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["changed_files"], serde_json::json!(["new.py"]));

    std::fs::write(root.join("outside.py"), "def bad():\n    return 1\n").unwrap();
    let outside = binary()
        .current_dir(root.join("subpkg"))
        .args(["check", ".", "--files", "../outside.py", "--output", "json"])
        .output()
        .unwrap();
    assert!(
        !outside.status.success(),
        "paths outside the checked root must be rejected"
    );
    assert!(
        String::from_utf8_lossy(&outside.stderr).contains("outside target root"),
        "{}",
        String::from_utf8_lossy(&outside.stderr)
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn check_catches_deep_route_and_schema_edits_and_auto_enables_contracts() {
    let root = temp_dir("deep-edits");
    init_git(&root);
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::create_dir_all(root.join("skills")).unwrap();
    std::fs::create_dir_all(root.join("routes")).unwrap();
    // Deliberately omit [rules] enable: check must auto-enable architecture_contract.
    std::fs::write(
        root.join("reforge.toml"),
        r#"version = 2
[codebase]
churn = "off"

[[architecture.layers]]
name = "lib-no-skills"
from = ["lib/**"]
forbid-import = ["skills"]

[[architecture.effects]]
name = "get-readonly"
entry = "http:GET"
forbid = ["db_write"]
"#,
    )
    .unwrap();
    std::fs::write(root.join("skills/helper.py"), "def run():\n    return 1\n").unwrap();
    std::fs::write(
        root.join("routes/tasks.py"),
        "\
class TaskPayload(BaseModel):
    order_id: str
    amount: int

@router.get('/tasks')
def list_tasks(cur):
    step1 = 1
    step2 = 2
    step3 = 3
    step4 = 4
    step5 = 5
    step6 = 6
    step7 = 7
    step8 = 8
    step9 = 9
    return step1 + step2 + step3 + step4 + step5 + step6 + step7 + step8 + step9

@router.post('/tasks')
def create_task(payload: TaskPayload):
    return {'id': payload.order_id, 'amount': payload.amount}
",
    )
    .unwrap();
    commit_all(&root, "clean baseline");

    // Edit deep inside list_tasks (> 10 lines after decorator) and add unused schema field.
    std::fs::write(
        root.join("routes/tasks.py"),
        "\
class TaskPayload(BaseModel):
    order_id: str
    amount: int
    unused_note: str

@router.get('/tasks')
def list_tasks(cur):
    step1 = 1
    step2 = 2
    step3 = 3
    step4 = 4
    step5 = 5
    step6 = 6
    step7 = 7
    step8 = 8
    step9 = 9
    cur.execute('INSERT INTO audit_log (msg) VALUES (%s)')
    return step1 + step2 + step3 + step4 + step5 + step6 + step7 + step8 + step9

@router.post('/tasks')
def create_task(payload: TaskPayload):
    return {'id': payload.order_id, 'amount': payload.amount}
",
    )
    .unwrap();
    std::fs::write(
        root.join("lib/violation.py"),
        "from skills.helper import run\ndef call():\n    return run()\n",
    )
    .unwrap();

    let arch_out = binary()
        .args(["check", root.to_str().unwrap(), "--output", "json"])
        .output()
        .unwrap();
    assert!(!arch_out.status.success());
    let arch_json: serde_json::Value = serde_json::from_slice(&arch_out.stdout).unwrap();
    let messages = arch_json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(
        messages.iter().any(|m| m.contains("lib-no-skills")),
        "expected auto-enabled layer violation, got {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("get-readonly")),
        "expected deep GET-write violation, got {messages:?}"
    );

    let input_out = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--rule",
            "reforge.codebase.ignored_boundary_input",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(!input_out.status.success());
    let input_json: serde_json::Value = serde_json::from_slice(&input_out.stdout).unwrap();
    assert!(
        input_json["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("unused_note"),
        "expected unused schema field unused_note, got {input_json}"
    );

    std::fs::remove_dir_all(root).unwrap();
}
