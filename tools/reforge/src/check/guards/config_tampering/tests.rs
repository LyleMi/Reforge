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
fn tightening_preset_to_strict_never_false_positives_on_function_similarity() {
    let old = "version = 2\n[codebase]\npreset = \"balanced\"\nfunction-similarity = 0.85\n";
    let new = "version = 2\n[codebase]\npreset = \"strict\"\n";
    let findings = diff_configs(old, new);
    assert!(
        findings.is_empty(),
        "switching balanced -> strict must not false-positive on function-similarity: {findings:?}"
    );

    let relaxed = "version = 2\n[codebase]\npreset = \"strict\"\nfunction-similarity = 0.95\n";
    let relaxed_findings = diff_configs(old, relaxed);
    assert!(
        relaxed_findings
            .iter()
            .any(|f| f.message.contains("function-similarity")),
        "explicitly raising function-similarity to 0.95 must still fire: {relaxed_findings:?}"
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
fn in_place_contract_gutting_across_all_sections_is_caught() {
    let old = r#"version = 2
[[architecture.layers]]
name = "core-isolation"
from = ["src/core/**", "src/domain/**"]
forbid-import = ["src/web", "src/cli"]
exempt = []

[[architecture.owners]]
name = "orders-table"
resource = "table:orders"
ops = ["read", "write"]
allowed = ["src/orders/**"]

[[architecture.effects]]
name = "get-readonly"
entry = "http:GET"
forbid = ["db_write", "file_write"]
require-guard = ["auth"]
exempt = []

[[dataflow.policies]]
name = "http-boundary"
language = "rust"
protected-paths = ["src/app/**", "src/service/**"]
adapter-paths = ["src/adapters/**"]
exempt-paths = []
[[dataflow.policies.sinks]]
path = "src/transport.rs"
symbol = "crate::transport::send"
[[dataflow.policies.sinks]]
path = "src/transport.rs"
symbol = "crate::transport::send_raw"
"#;

    // Gut every contract in-place while preserving all `name` values.
    let gutted = r#"version = 2
[[architecture.layers]]
name = "core-isolation"
from = ["src/core/**"]
forbid-import = ["src/web"]
exempt = ["src/core/hack.rs"]

[[architecture.owners]]
name = "orders-table"
resource = "table:orders"
ops = ["write"]
allowed = ["src/orders/**", "src/routes/**"]

[[architecture.effects]]
name = "get-readonly"
entry = "http:GET"
forbid = ["db_write"]
require-guard = []
exempt = ["src/routes/hack.py"]

[[dataflow.policies]]
name = "http-boundary"
language = "rust"
protected-paths = ["src/app/**"]
adapter-paths = ["src/adapters/**", "src/app/**"]
exempt-paths = ["src/app/bypass.rs"]
[[dataflow.policies.sinks]]
path = "src/transport.rs"
symbol = "crate::transport::send"
"#;

    let findings = diff_configs(old, gutted);
    for expected in [
        "core-isolation",
        "src/domain/**",
        "src/cli",
        "src/core/hack.rs",
        "orders-table",
        "removes `read` from `ops`",
        "src/routes/**",
        "get-readonly",
        "file_write",
        "auth",
        "src/routes/hack.py",
        "http-boundary",
        "src/service/**",
        "src/app/bypass.rs",
        "crate::transport::send_raw",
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

[[architecture.owners]]
name = "orders-table"
resource = "table:orders"
ops = ["read", "write"]
allowed = ["src/orders/**"]

[[architecture.effects]]
name = "get-readonly"
entry = "http:GET"
forbid = ["any_write"]
require-guard = ["auth", "csrf"]
exempt = []

[[dataflow.policies]]
name = "http-boundary"
language = "rust"
protected-paths = ["src/app/**", "src/service/**", "src/jobs/**"]
adapter-paths = ["src/adapters/**"]
exempt-paths = []
[[dataflow.policies.sinks]]
path = "src/transport.rs"
symbol = "crate::transport::send"
[[dataflow.policies.sinks]]
path = "src/transport.rs"
symbol = "crate::transport::send_raw"
[[dataflow.policies.sinks]]
path = "src/transport.rs"
symbol = "crate::transport::send_batch"
"#;
    let tightened_findings = diff_configs(old, tightened);
    assert!(
        tightened_findings.is_empty(),
        "tightening contracts must not fire config_tampering: {tightened_findings:?}"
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
