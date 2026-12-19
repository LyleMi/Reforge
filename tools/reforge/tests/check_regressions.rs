mod common;

use common::{TestWorkspace, binary, finding_messages};

#[test]
fn check_baseline_skips_matching_preexisting_catches_new_and_fails_closed_on_mismatch() {
    let ws = TestWorkspace::git_repo("baseline-mode");
    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.redefined_name\"]\n[codebase]\nchurn = \"auto\"\n",
    );
    ws.write(
        "a.py",
        "def dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    ws.commit_all("baseline with preexisting issue");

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
        "baseline capture failed: {}",
        String::from_utf8_lossy(&base_out.stderr)
    );

    // Touch a.py without introducing a new issue; matching baseline must skip preexisting.
    ws.write(
        "a.py",
        "# harmless comment\ndef dup():\n    return 1\n\ndef dup():\n    return 2\n",
    );
    let (unchanged_out, unchanged_json) = ws.check_json(&["--baseline", baseline]);
    assert!(
        unchanged_out.status.success(),
        "matching baseline should pass: stdout={} stderr={}",
        String::from_utf8_lossy(&unchanged_out.stdout),
        String::from_utf8_lossy(&unchanged_out.stderr)
    );
    assert_eq!(unchanged_json["status"], "pass");
    assert_eq!(unchanged_json["finding_count"], 0);
    assert_eq!(unchanged_json["skipped_preexisting"], 1);
    assert!(unchanged_json.get("unknown_baseline").is_none());

    // Add a genuinely new issue in b.py; baseline check must flag only b.py.
    ws.write(
        "b.py",
        "def fresh():\n    return 1\n\ndef fresh():\n    return 2\n",
    );
    let (new_out, new_json) = ws.check_json(&["--baseline", baseline]);
    assert!(!new_out.status.success(), "new issue must fail check");
    assert_eq!(new_json["status"], "fail");
    assert_eq!(new_json["finding_count"], 1);
    assert_eq!(
        new_json["findings"][0]["changed_locations"][0]["path"],
        "b.py"
    );

    // Override config so baseline provenance no longer matches; check must fail closed.
    let (mismatch_out, mismatch_json) = ws.check_json(&[
        "--baseline",
        baseline,
        "--set",
        "codebase.max-file-lines=123",
    ]);
    assert!(
        !mismatch_out.status.success(),
        "mismatched baseline provenance must fail closed"
    );
    assert_eq!(mismatch_json["status"], "fail");
    let unknowns = mismatch_json["unknown_baseline"].as_array().unwrap();
    assert!(
        unknowns
            .iter()
            .any(|entry| entry["reason"] == "analysis_config_changed"),
        "expected analysis_config_changed in {unknowns:?}"
    );
}

#[test]
fn check_staged_diff_ref_and_subpackage_explicit_files() {
    let ws = TestWorkspace::git_repo("git-modes");
    ws.write("subpkg/app.py", "def ok():\n    return 1\n");
    ws.commit_all("clean initial");

    ws.write(
        "subpkg/app.py",
        "def bad():\n    return 1\n\ndef bad():\n    return 2\n",
    );
    ws.commit_all("introduce redefined_name");

    // --diff HEAD~1 catches committed regression.
    let (diff_out, diff_json) = ws.check_json(&[
        "--diff",
        "HEAD~1",
        "--rule",
        "reforge.codebase.redefined_name",
    ]);
    assert!(!diff_out.status.success());
    assert_eq!(diff_json["scope"], "diff:HEAD~1");
    assert_eq!(diff_json["finding_count"], 1);

    // Stage one broken file and leave another broken file unstaged.
    ws.write(
        "subpkg/staged.py",
        "def s():\n    return 1\n\ndef s():\n    return 2\n",
    );
    ws.git(&["add", "subpkg/staged.py"]);
    ws.write(
        "subpkg/unstaged.py",
        "def u():\n    return 1\n\ndef u():\n    return 2\n",
    );

    let (staged_out, staged_json) =
        ws.check_json(&["--staged", "--rule", "reforge.codebase.redefined_name"]);
    assert!(!staged_out.status.success());
    assert_eq!(staged_json["scope"], "staged");
    assert_eq!(
        staged_json["changed_files"],
        serde_json::json!(["subpkg/staged.py"])
    );
    assert_eq!(staged_json["finding_count"], 1);

    // Explicit --files path relative to cwd when target is subpkg must normalize cleanly.
    let subpkg_out = binary()
        .current_dir(&*ws)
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
}

#[test]
fn check_surface_ratchets_catch_rust_arg_skip_tests_docs_ignored_and_respect_rule_filter() {
    let ws = TestWorkspace::git_repo("surface-ratchets");
    ws.write(
        "reforge.toml",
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
    );
    ws.write("src/cli.rs", "pub struct Cli {}\n");
    ws.commit_all("clean baseline");

    ws.write(
        "src/cli.rs",
        "pub struct Cli {\n    #[arg(long)]\n    pub secret_knob: bool,\n}\n",
    );
    ws.write(
        "tests/test_cli.py",
        "import os\ndef test_knob():\n    p.add_argument('--test-only')\n    return os.getenv('TEST_KEY')\n",
    );
    ws.write(
        "docs/guide.md",
        "Example:\n`p.add_argument('--doc-flag')`\n`os.getenv('DOC_KEY')`\n",
    );
    ws.write("vendor/third_party.py", "p.add_argument('--vendor-flag')\n");
    ws.write("src/positional.py", "p.add_argument('input')\n");

    let (out, parsed) = ws.check_json(&[]);
    assert!(!out.status.success(), "Rust #[arg(long)] must trip ratchet");
    let findings = parsed["findings"].as_array().unwrap();
    assert_eq!(
        findings.len(),
        1,
        "expected only src/cli.rs finding, got {findings:?}"
    );
    assert_eq!(findings[0]["changed_locations"][0]["path"], "src/cli.rs");
    assert_eq!(findings[0]["rule"], "reforge.architecture.surface_ratchet");

    let (files_out, files_json) = ws.check_json(&["--files", "src/cli.rs"]);
    assert!(
        !files_out.status.success(),
        "explicit --files mode must still enforce surface ratchets"
    );
    assert_eq!(
        files_json["findings"][0]["rule"],
        "reforge.architecture.surface_ratchet"
    );

    // Explicit unrelated --rule must not run surface ratchets.
    let (filtered_out, _) = ws.check_json(&["--rule", "reforge.codebase.large_file"]);
    assert!(
        filtered_out.status.success(),
        "unrelated --rule should skip surface ratchets: {}",
        String::from_utf8_lossy(&filtered_out.stdout)
    );
}

#[test]
fn check_clean_tree_still_validates_rules_and_baseline() {
    let ws = TestWorkspace::git_repo("empty-diff-validation");
    ws.write("app.py", "def ok():\n    return 1\n");
    ws.commit_all("initial");

    let (unknown_rule, _) = ws.check_json(&["--rule", "reforge.codebase.not_a_rule"]);
    assert!(
        !unknown_rule.status.success(),
        "clean tree must still reject unknown --rule"
    );
    assert!(
        String::from_utf8_lossy(&unknown_rule.stderr).contains("unknown rule"),
        "{}",
        String::from_utf8_lossy(&unknown_rule.stderr)
    );

    let missing = ws.join("missing-baseline.json");
    let (missing_baseline, _) = ws.check_json(&["--baseline", missing.to_str().unwrap()]);
    assert!(
        !missing_baseline.status.success(),
        "clean tree must still reject a missing baseline"
    );
}

#[test]
fn check_selects_surface_ratchet_rule_by_id() {
    let ws = TestWorkspace::git_repo("surface-ratchet-id");
    ws.write(
        "reforge.toml",
        "version = 2\n[codebase]\nchurn = \"off\"\n[architecture.ratchets]\nforbid-new-cli-flags = true\n",
    );
    ws.write("cli.py", "def ok():\n    return 1\n");
    ws.commit_all("baseline");
    ws.write("cli.py", "p.add_argument('--new-flag')\n");

    let (out, parsed) = ws.check_json(&["--rule", "reforge.architecture.surface_ratchet"]);
    assert!(
        !out.status.success(),
        "ratchet rule ID must be accepted and fail on a new flag: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        parsed["findings"][0]["rule"],
        "reforge.architecture.surface_ratchet"
    );
}

#[test]
fn check_explicit_files_normalizes_missing_subpath_and_rejects_outside_root() {
    let ws = TestWorkspace::new("explicit-paths");
    ws.write("subpkg/existing.py", "def ok():\n    return 1\n");

    let out = binary()
        .current_dir(&*ws)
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

    ws.write("outside.py", "def bad():\n    return 1\n");
    let outside = binary()
        .current_dir(ws.join("subpkg"))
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
}

#[test]
fn check_catches_deep_route_and_schema_edits_and_auto_enables_contracts() {
    let ws = TestWorkspace::git_repo("deep-edits");
    // Deliberately omit [rules] enable: check must auto-enable architecture_contract.
    ws.write(
        "reforge.toml",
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
    );
    ws.write("skills/helper.py", "def run():\n    return 1\n");
    ws.write(
        "routes/tasks.py",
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
    );
    ws.commit_all("clean baseline");

    // Edit deep inside list_tasks (> 10 lines after decorator) and add unused schema field.
    ws.write(
        "routes/tasks.py",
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
    );
    ws.write(
        "lib/violation.py",
        "from skills.helper import run\ndef call():\n    return run()\n",
    );

    let (arch_out, arch_json) = ws.check_json(&[]);
    assert!(!arch_out.status.success());
    let messages = finding_messages(&arch_json);
    assert!(
        messages.iter().any(|m| m.contains("lib-no-skills")),
        "expected auto-enabled layer violation, got {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("get-readonly")),
        "expected deep GET-write violation, got {messages:?}"
    );

    let (input_out, input_json) =
        ws.check_json(&["--rule", "reforge.codebase.ignored_boundary_input"]);
    assert!(!input_out.status.success());
    assert!(
        input_json["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("unused_note"),
        "expected unused schema field unused_note, got {input_json}"
    );
}
