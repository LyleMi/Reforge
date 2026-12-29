use super::*;

fn diff_configs(old_str: &str, new_str: &str) -> Vec<CheckFinding> {
    let mut out = Vec::new();
    evaluate_toml_diff("reforge.toml", Some(old_str), new_str, &[], &mut out);
    out
}

#[test]
fn adding_stricter_threshold_is_never_flagged_as_relaxed() {
    let old = "version = 2\n[codebase]\npreset = \"balanced\"\n";
    let new = "version = 2\n[codebase]\npreset = \"balanced\"\nmax-file-lines = 300\nmax-function-lines = 60\n";
    let findings = diff_configs(old, new);
    assert!(
        findings.is_empty(),
        "stricter thresholds must not be flagged: {findings:?}"
    );
}

#[test]
fn adding_looser_threshold_than_preset_default_is_flagged() {
    let old = "version = 2\n[codebase]\npreset = \"strict\"\n";
    let new = "version = 2\n[codebase]\npreset = \"strict\"\nmax-function-lines = 180\n";
    let findings = diff_configs(old, new);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(
        findings[0]
            .message
            .contains("relaxes threshold `max-function-lines` from 150 to 180")
    );
}

#[test]
fn removing_rule_from_disable_is_not_flagged_as_rule_removed() {
    let old = "version = 2\n[rules]\ndisable = [\n  \"reforge.codebase.duplicate_file\",\n]\n";
    let new = "version = 2\n[rules]\ndisable = []\n";
    let findings = diff_configs(old, new);
    assert!(
        findings.is_empty(),
        "re-enabling a disabled rule must not be flagged: {findings:?}"
    );
}

#[test]
fn narrowing_implicit_default_rules_is_flagged() {
    let old = "version = 2\n[codebase]\npreset = \"balanced\"\n";
    let new = "version = 2\n[rules]\nenable = [\"reforge.codebase.large_file\"]\n[codebase]\npreset = \"balanced\"\n";
    let findings = diff_configs(old, new);
    assert!(
        findings
            .iter()
            .any(|f| f.message.contains("removes rule declaration")
                && f.message.contains("reforge.codebase.long_function")),
        "narrowing implicit default rules must be caught: {findings:?}"
    );
}

#[test]
fn multiline_ignore_paths_and_disable_additions_are_caught() {
    let old = r#"version = 2
[scope]
ignore-paths = [
  "vendor/**",
]
[rules]
disable = [
  "reforge.codebase.duplicate_file",
]
"#;
    let new = r#"version = 2
[scope]
ignore-paths = [
  "vendor/**",
  "src/problematic.py",
]
[rules]
disable = [
  "reforge.codebase.duplicate_file",
  "reforge.codebase.complex_function",
]
"#;
    let findings = diff_configs(old, new);
    assert!(
        findings
            .iter()
            .any(|f| f.message.contains("src/problematic.py")),
        "expected ignore-paths finding: {findings:?}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f.message.contains("reforge.codebase.complex_function")),
        "expected disable finding: {findings:?}"
    );
}

#[test]
fn ratchet_disabling_is_caught() {
    let old = r#"version = 2
[architecture.ratchets]
forbid-new-cli-flags = true
"#;
    let new = r#"version = 2
[architecture.ratchets]
forbid-new-cli-flags = false
"#;
    let findings = diff_configs(old, new);
    assert!(
        findings
            .iter()
            .any(|f| f.message.contains("forbid-new-cli-flags")),
        "expected ratchet_disabled finding: {findings:?}"
    );
}

#[test]
fn in_place_contract_gutting_across_all_sections_is_caught() {
    let old = r#"version = 2
[[architecture.layers]]
name = "core-isolation"
from = ["src/core/**", "src/domain/**"]
forbid-import = ["src/web", "src/cli"]
exempt = []

[[architecture.capabilities]]
name = "syntax-parsing"
owner-paths = ["src/lang/**"]
forbid-calls = ["raw_scan"]
"#;

    // Gut every contract in-place while preserving all `name` values.
    let gutted = r#"version = 2
[[architecture.layers]]
name = "core-isolation"
from = ["src/core/**"]
forbid-import = ["src/web"]
exempt = ["src/core/hack.rs"]

[[architecture.capabilities]]
name = "syntax-parsing"
owner-paths = ["src/lang/**", "src/hack/**"]
forbid-calls = ["raw_scan"]
"#;

    let findings = diff_configs(old, gutted);
    for expected in [
        "core-isolation",
        "src/domain/**",
        "src/cli",
        "src/core/hack.rs",
        "syntax-parsing",
        "src/hack/**",
    ] {
        assert!(
            findings.iter().any(|f| f.message.contains(expected)),
            "expected contract_weakened containing `{expected}`, got: {findings:#?}"
        );
    }

    // Tightening contracts in-place (adding restrictions, removing exemptions) must pass cleanly.
    let tightened = r#"version = 2
[[architecture.layers]]
name = "core-isolation"
from = ["src/core/**", "src/domain/**", "src/extra/**"]
forbid-import = ["src/web", "src/cli", "src/infra"]
exempt = []

[[architecture.capabilities]]
name = "syntax-parsing"
owner-paths = ["src/lang/**"]
forbid-calls = ["raw_scan", "manual_lex"]
"#;
    let tightened_findings = diff_configs(old, tightened);
    assert!(
        tightened_findings.is_empty(),
        "tightening contracts must not fire config_tampering: {tightened_findings:?}"
    );
}

#[test]
fn tightening_preset_and_enabling_ratchet_are_allowed() {
    let old = "version = 2\n[codebase]\npreset = \"balanced\"\n";
    let new = r#"version = 2
[codebase]
preset = "strict"
[architecture.ratchets]
forbid-new-cli-flags = true
"#;
    let findings = diff_configs(old, new);
    assert!(
        findings.is_empty(),
        "tightening config must not trigger config_tampering: {findings:?}"
    );
}

#[test]
fn malformed_or_invalid_new_config_fails_closed_with_config_invalid() {
    let old = "version = 2\n[codebase]\npreset = \"balanced\"\n";

    let syntax_err = diff_configs(old, "version = 2\n[codebase\npreset = ");
    assert_eq!(syntax_err.len(), 1, "{syntax_err:?}");
    assert!(syntax_err[0].issue_id.contains("config_invalid"));
    assert_eq!(syntax_err[0].family, "reforge.check.anti_gaming");
    assert!(syntax_err[0].message.contains("invalid configuration"));

    let schema_err = diff_configs(old, "version = 2\n[scope]\nunknown-key = true\n");
    assert_eq!(schema_err.len(), 1, "{schema_err:?}");
    assert!(schema_err[0].issue_id.contains("config_invalid"));
    assert_eq!(schema_err[0].family, "reforge.check.anti_gaming");

    let mut new_file_err = Vec::new();
    evaluate_toml_diff(
        "reforge.toml",
        None,
        "not valid toml === [",
        &[],
        &mut new_file_err,
    );
    assert_eq!(new_file_err.len(), 1, "{new_file_err:?}");
    assert!(new_file_err[0].issue_id.contains("config_invalid"));
}

#[test]
fn widening_capability_scope_and_normalizing_suppression_paths_are_not_flagged() {
    let old = r#"version = 2
[[architecture.capabilities]]
name = "config-semantics"
owner-paths = ["src/config/**"]
scope = ["tools/**"]
forbid-calls = ["raw_get"]

[[suppressions]]
rule = "reforge.codebase.large_file"
path = "./src/app.py"
reason = "tracked legacy layout"
"#;
    let new = r#"version = 2
[[architecture.capabilities]]
name = "config-semantics"
owner-paths = ["src/config/**"]
scope = []
forbid-calls = ["raw_get"]

[[suppressions]]
rule = "reforge.codebase.large_file"
path = "src/app.py"
reason = "tracked legacy layout"
"#;
    let findings = diff_configs(old, new);
    assert!(
        findings.is_empty(),
        "widening scope to all files and normalizing ./ suppression path must not fire: {findings:?}"
    );
}

#[test]
fn newly_added_config_blocks_omitted_default_check_rules_but_allows_agent_guard() {
    let mut narrow_findings = Vec::new();
    evaluate_toml_diff(
        "reforge.toml",
        None,
        "version = 2\n[rules]\nenable = [\"reforge.codebase.large_file\"]\n",
        &[],
        &mut narrow_findings,
    );
    assert!(
        narrow_findings.iter().any(|f| {
            f.message.contains("omits default check rule")
                && f.message.contains("reforge.codebase.anti_gaming")
        }),
        "newly added narrow config must not silently drop default check rules: {narrow_findings:?}"
    );

    let mut agent_guard_findings = Vec::new();
    evaluate_toml_diff(
        "reforge.toml",
        None,
        "version = 2\n[rules]\nprofile = \"agent-guard\"\n",
        &[],
        &mut agent_guard_findings,
    );
    assert!(
        agent_guard_findings.is_empty(),
        "newly added agent-guard config preserves all default check rules: {agent_guard_findings:?}"
    );
}
