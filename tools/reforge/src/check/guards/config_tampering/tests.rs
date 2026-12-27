use super::*;

fn diff_configs(old_str: &str, new_str: &str) -> Vec<CheckFinding> {
    let old_toml: toml::Value = toml::from_str(old_str).unwrap();
    let new_toml: toml::Value = toml::from_str(new_str).unwrap();
    let diff = ConfigDiff {
        view: ConfigDiffView {
            display_path: "reforge.toml",
            new_text: new_str,
            added_lines: &[],
        },
        old_toml: &old_toml,
        new_toml: &new_toml,
    };
    let mut out = Vec::new();
    diff.evaluate(&mut out);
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
    let new = "version = 2\n[codebase]\npreset = \"strict\"\nmax-function-lines = 75\n";
    let findings = diff_configs(old, new);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(
        findings[0]
            .message
            .contains("relaxes threshold `max-function-lines` from 60 to 75")
    );
}

#[test]
fn removing_rule_from_disable_is_not_flagged_as_rule_removed() {
    let old = "version = 2\n[rules]\ndisable = [\n  \"reforge.codebase.debt_marker\",\n]\n";
    let new = "version = 2\n[rules]\ndisable = []\n";
    let findings = diff_configs(old, new);
    assert!(
        findings.is_empty(),
        "re-enabling a disabled rule must not be flagged: {findings:?}"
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
  "reforge.codebase.debt_marker",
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
  "reforge.codebase.debt_marker",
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
fn dataflow_search_budget_reduction_and_ratchet_disabling_are_caught() {
    let old = r#"version = 2
[architecture.ratchets]
forbid-new-cli-flags = true
[dataflow.search]
max-path-steps = 24
"#;
    let new = r#"version = 2
[architecture.ratchets]
forbid-new-cli-flags = false
[dataflow.search]
max-path-steps = 4
"#;
    let findings = diff_configs(old, new);
    assert!(
        findings
            .iter()
            .any(|f| f.message.contains("forbid-new-cli-flags")),
        "expected ratchet_disabled finding: {findings:?}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f.message.contains("relaxes threshold `max-path-steps` from 24 to 4")),
        "expected dataflow search relaxation finding: {findings:?}"
    );
}

#[test]
fn raising_dataflow_search_budget_and_enabling_ratchet_are_allowed() {
    let old = "version = 2\n[codebase]\npreset = \"balanced\"\n";
    let new = r#"version = 2
[codebase]
preset = "strict"
[architecture.ratchets]
forbid-new-cli-flags = true
[dataflow.search]
max-path-steps = 48
"#;
    let findings = diff_configs(old, new);
    assert!(
        findings.is_empty(),
        "tightening config must not trigger config_tampering: {findings:?}"
    );
}
