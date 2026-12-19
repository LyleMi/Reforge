mod common;

use common::{TestWorkspace, binary};

#[test]
fn check_passes_fast_when_working_tree_has_no_changes() {
    let ws = TestWorkspace::git_repo("clean");
    ws.write("app.py", "def ok():\n    return 1\n");
    ws.commit_all("initial");

    let (output, parsed) = ws.check_json(&[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(parsed["status"], "pass");
    assert_eq!(parsed["changed_files"].as_array().unwrap().len(), 0);
    assert_eq!(parsed["finding_count"], 0);
}

#[test]
fn check_flags_shadowed_abstraction_with_reuse_candidate() {
    let ws = TestWorkspace::git_repo("shadow");
    ws.write(
        "shared/email_validator.py",
        "def validate_email(raw: str) -> bool:\n    return '@' in raw and '.' in raw\n",
    );
    ws.write(
        "forms/legacy_email_validator.py",
        "def validate_email(raw: str) -> bool:\n    return '@' in raw\n",
    );
    ws.commit_all("baseline");

    // Agent adds a third copy in a new form file.
    ws.write(
        "forms/signup_email_validator.py",
        "def validate_email(raw: str) -> bool:\n    return '@' in raw.strip()\n",
    );

    let (output, parsed) = ws.check_json(&["--rule", "reforge.codebase.shadowed_abstraction"]);
    assert!(
        !output.status.success(),
        "expected check to fail on new duplication"
    );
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
}

#[test]
fn check_large_file_ratchet_blocks_growth_and_allows_shrinking() {
    let ws = TestWorkspace::git_repo("ratchet");
    let mut lines = String::new();
    for index in 0..70 {
        lines.push_str(&format!("VALUE_{index} = {index}\n"));
    }
    ws.write("big.py", &lines);
    ws.commit_all("baseline oversized file");

    // Growing an already-large file must fail.
    let mut grown = lines.clone();
    grown.push_str("EXTRA_1 = 1\nEXTRA_2 = 2\nEXTRA_3 = 3\n");
    ws.write("big.py", &grown);

    let args = [
        "--rule",
        "reforge.codebase.large_file",
        "--set",
        "codebase.max-file-lines=50",
    ];
    let (grow_out, grow_json) = ws.check_json(&args);
    assert!(
        !grow_out.status.success(),
        "growth on oversized file must fail"
    );
    assert_eq!(grow_json["status"], "fail");
    assert!(
        grow_json["findings"][0]["action_hint"]
            .as_str()
            .unwrap()
            .contains("grew by +3 lines")
    );

    // Shrinking the same still-oversized file (65 > 50 lines) must pass.
    let shrunk = lines.lines().take(65).collect::<Vec<_>>().join("\n") + "\n";
    ws.write("big.py", &shrunk);

    let (shrink_out, shrink_json) = ws.check_json(&args);
    assert!(
        shrink_out.status.success(),
        "shrinking oversized file should pass: {}",
        String::from_utf8_lossy(&shrink_out.stderr)
    );
    assert_eq!(shrink_json["status"], "pass");
    assert_eq!(shrink_json["skipped_preexisting"], 1);
}

#[test]
fn check_flags_dependency_cycle_introduced_by_diff() {
    let ws = TestWorkspace::git_repo("cycle");
    ws.write(
        "src/route.ts",
        "import { loadUser } from './service';\nexport function locale() { return 'en'; }\nexport function handle(id: string) { return loadUser(id); }\n",
    );
    ws.write(
        "src/service.ts",
        "import { formatName } from './formatter';\nexport function loadUser(id: string) { return formatName(id); }\n",
    );
    ws.write(
        "src/formatter.ts",
        "export function formatName(name: string) { return name.trim(); }\n",
    );
    ws.commit_all("acyclic baseline");

    // Agent imports back from route.ts into formatter.ts, closing the loop.
    ws.write(
        "src/formatter.ts",
        "import { locale } from './route';\nexport function formatName(name: string) { return `${locale()}:${name.trim()}`; }\n",
    );

    let (output, parsed) = ws.check_json(&["--rule", "reforge.codebase.dependency_cycle"]);
    assert!(
        !output.status.success(),
        "expected dependency cycle to fail check"
    );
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
}

#[test]
fn check_explicit_files_mode_works_without_git_and_advisory_exits_zero() {
    let ws = TestWorkspace::new("no-git");
    ws.write(
        "dup.py",
        "def check():\n    return 1\n\ndef check():\n    return 2\n",
    );

    let output = binary()
        .args([
            "check",
            ws.to_str().unwrap(),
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
}
