mod common;

use common::{binary, commit_all, init_git as init_git_repo, temp_dir};

#[test]
fn check_passes_fast_when_working_tree_has_no_changes() {
    let root = temp_dir("clean");
    init_git_repo(&root);
    std::fs::write(root.join("app.py"), "def ok():\n    return 1\n").unwrap();
    commit_all(&root, "initial");

    let output = binary()
        .args(["check", root.to_str().unwrap(), "--output", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(parsed["status"], "pass");
    assert_eq!(parsed["changed_files"].as_array().unwrap().len(), 0);
    assert_eq!(parsed["finding_count"], 0);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn check_flags_shadowed_abstraction_with_reuse_candidate() {
    let root = temp_dir("shadow");
    init_git_repo(&root);
    std::fs::create_dir_all(root.join("shared")).unwrap();
    std::fs::create_dir_all(root.join("forms")).unwrap();
    std::fs::write(
        root.join("shared/email_validator.py"),
        "def validate_email(raw: str) -> bool:\n    return '@' in raw and '.' in raw\n",
    )
    .unwrap();
    std::fs::write(
        root.join("forms/legacy_email_validator.py"),
        "def validate_email(raw: str) -> bool:\n    return '@' in raw\n",
    )
    .unwrap();
    commit_all(&root, "baseline");

    // Agent adds a third copy in a new form file.
    std::fs::write(
        root.join("forms/signup_email_validator.py"),
        "def validate_email(raw: str) -> bool:\n    return '@' in raw.strip()\n",
    )
    .unwrap();

    let output = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--rule",
            "reforge.codebase.shadowed_abstraction",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "expected check to fail on new duplication"
    );
    let parsed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(parsed["status"], "fail");
    assert_eq!(parsed["finding_count"], 1);
    let finding = &parsed["findings"][0];
    assert_eq!(finding["rule"], "reforge.codebase.shadowed_abstraction");
    assert_eq!(
        finding["changed_locations"][0]["path"],
        "forms/signup_email_validator.py"
    );
    assert_eq!(
        finding["reuse_candidates"][0]["path"],
        "shared/email_validator.py"
    );
    assert!(
        finding["action_hint"]
            .as_str()
            .unwrap()
            .contains("shared/email_validator.py")
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn check_large_file_ratchet_blocks_growth_and_allows_shrinking() {
    let root = temp_dir("ratchet");
    init_git_repo(&root);
    let mut lines = String::new();
    for index in 0..70 {
        lines.push_str(&format!("VALUE_{index} = {index}\n"));
    }
    std::fs::write(root.join("big.py"), &lines).unwrap();
    commit_all(&root, "baseline oversized file");

    // Growing an already-large file must fail.
    let mut grown = lines.clone();
    grown.push_str("EXTRA_1 = 1\nEXTRA_2 = 2\nEXTRA_3 = 3\n");
    std::fs::write(root.join("big.py"), &grown).unwrap();

    let grow_out = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--rule",
            "reforge.codebase.large_file",
            "--set",
            "codebase.max-file-lines=50",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        !grow_out.status.success(),
        "growth on oversized file must fail"
    );
    let grow_json: serde_json::Value = serde_json::from_slice(&grow_out.stdout).unwrap();
    assert_eq!(grow_json["status"], "fail");
    assert!(
        grow_json["findings"][0]["action_hint"]
            .as_str()
            .unwrap()
            .contains("grew by +3 lines")
    );

    // Shrinking the same still-oversized file (65 > 50 lines) must pass.
    let shrunk = lines.lines().take(65).collect::<Vec<_>>().join("\n") + "\n";
    std::fs::write(root.join("big.py"), shrunk).unwrap();

    let shrink_out = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--rule",
            "reforge.codebase.large_file",
            "--set",
            "codebase.max-file-lines=50",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        shrink_out.status.success(),
        "shrinking oversized file should pass: {}",
        String::from_utf8_lossy(&shrink_out.stderr)
    );
    let shrink_json: serde_json::Value = serde_json::from_slice(&shrink_out.stdout).unwrap();
    assert_eq!(shrink_json["status"], "pass");
    assert_eq!(shrink_json["skipped_preexisting"], 1);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn check_flags_dependency_cycle_introduced_by_diff() {
    let root = temp_dir("cycle");
    init_git_repo(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/route.ts"),
        "import { loadUser } from './service';\nexport function locale() { return 'en'; }\nexport function handle(id: string) { return loadUser(id); }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/service.ts"),
        "import { formatName } from './formatter';\nexport function loadUser(id: string) { return formatName(id); }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/formatter.ts"),
        "export function formatName(name: string) { return name.trim(); }\n",
    )
    .unwrap();
    commit_all(&root, "acyclic baseline");

    // Agent imports back from route.ts into formatter.ts, closing the loop.
    std::fs::write(
        root.join("src/formatter.ts"),
        "import { locale } from './route';\nexport function formatName(name: string) { return `${locale()}:${name.trim()}`; }\n",
    )
    .unwrap();

    let output = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--rule",
            "reforge.codebase.dependency_cycle",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "expected dependency cycle to fail check"
    );
    let parsed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(parsed["status"], "fail");
    assert_eq!(
        parsed["findings"][0]["rule"],
        "reforge.codebase.dependency_cycle"
    );
    assert!(
        parsed["findings"][0]["action_hint"]
            .as_str()
            .unwrap()
            .contains("src/formatter.ts")
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn check_explicit_files_mode_works_without_git_and_advisory_exits_zero() {
    let root = temp_dir("no-git");
    std::fs::write(
        root.join("dup.py"),
        "def check():\n    return 1\n\ndef check():\n    return 2\n",
    )
    .unwrap();

    let output = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--files",
            "dup.py",
            "--rule",
            "reforge.codebase.redefined_name",
            "--advisory",
            "--output",
            "human",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "advisory mode should exit 0: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("reforge check: FAIL"));
    assert!(stdout.contains("reforge.codebase.redefined_name"));

    std::fs::remove_dir_all(root).unwrap();
}
