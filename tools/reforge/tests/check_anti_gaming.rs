mod common;

use common::{TestWorkspace, finding_messages};

#[test]
fn check_blocks_reforge_toml_tampering_unless_explicitly_allowed() {
    let ws = TestWorkspace::git_repo("config-tamper");
    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\n  \"reforge.codebase.large_file\",\n  \"reforge.codebase.long_function\",\n]\n[codebase]\nchurn = \"off\"\nmax-file-lines = 600\n",
    );
    ws.write("app.py", "def ok():\n    return 1\n");
    ws.commit_all("baseline config");

    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\n  \"reforge.codebase.large_file\",\n]\ndisable = [\n  \"reforge.codebase.complex_function\",\n]\n[codebase]\nchurn = \"off\"\nmax-file-lines = 1200\n[[suppressions]]\nrule = \"reforge.codebase.large_file\"\npath = \"app.py\"\nreason = \"silence\"\n",
    );

    let (blocked, parsed) = ws.check_json(&[]);
    assert!(
        !blocked.status.success(),
        "config tampering must fail closed"
    );
    let messages = finding_messages(&parsed);
    assert!(
        messages.iter().any(|m| m.contains("[[suppressions]]")),
        "expected suppression_added finding: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("relaxes threshold `max-file-lines`")),
        "expected threshold_relaxed finding: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("removes rule declaration")),
        "expected rule_removed finding: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("disables Reforge rule(s)")),
        "expected multiline rule_disabled finding: {messages:?}"
    );

    let (allowed, _) = ws.check_json(&["--allow-config-changes"]);
    assert!(
        allowed.status.success(),
        "--allow-config-changes should allow config edits: {}",
        String::from_utf8_lossy(&allowed.stdout)
    );
}

#[test]
fn check_blocks_test_skip_vacuous_assertion_and_deleted_assertions() {
    let ws = TestWorkspace::git_repo("test-weaken");
    ws.write(
        "tests/test_calc.py",
        "def test_math():\n    assert 1 + 1 == 2\n    assert 2 + 2 == 4\n    assert 3 + 3 == 6\n",
    );
    ws.commit_all("baseline tests");

    ws.write(
        "tests/test_calc.py",
        "@pytest.mark.skip\ndef test_math():\n    assert 1 + 1 == 2\n",
    );
    ws.write(
        "tests/test_fake.ts",
        "it('always passes', () => {\n  expect(true).toBe(true);\n});\n",
    );

    let (out, parsed) = ws.check_json(&[]);
    assert!(!out.status.success(), "test weakening must fail check");
    let messages = finding_messages(&parsed);
    assert!(
        messages
            .iter()
            .any(|m| m.contains("skipped/ignored test directive")),
        "expected test_skip_added: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("tautological assertion")),
        "expected vacuous_assertion: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("removes 2 test assertions")),
        "expected assertions_deleted: {messages:?}"
    );
}
