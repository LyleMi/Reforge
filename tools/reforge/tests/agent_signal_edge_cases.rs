mod common;

use common::{analyze_json, issue_messages, temp_dir};

#[test]
fn architecture_forbid_call_matches_tokens_not_substrings_or_definitions() {
    let root = temp_dir("forbid-call-tokens");
    std::fs::write(
        root.join("reforge.toml"),
        r#"version = 2
[rules]
enable = ["reforge.codebase.architecture_contract"]
[codebase]
churn = "off"
[[architecture.layers]]
name = "lib-no-calls"
from = ["lib/**"]
forbid-call = ["forbidden_fn"]
"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::write(
        root.join("lib/a_safe.py"),
        "def caller():\n    return not_forbidden_fn()\n",
    )
    .unwrap();
    std::fs::write(
        root.join("lib/b_bad.py"),
        "def caller():\n    return forbidden_fn()\n",
    )
    .unwrap();
    std::fs::write(
        root.join("lib/c_def.py"),
        "def forbidden_fn():\n    return 1\n",
    )
    .unwrap();

    let report = analyze_json(&root);
    let messages = issue_messages(&report);
    assert!(
        messages.iter().any(|m| m.contains("lib/b_bad.py")),
        "{messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("lib/a_safe.py")),
        "substring match must not flag not_forbidden_fn: {messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("lib/c_def.py")),
        "definition line must not count as a forbidden call: {messages:?}"
    );

    std::fs::remove_dir_all(root).unwrap();
}
