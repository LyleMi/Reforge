mod common;

use common::{analyze_json, binary, issue_messages, temp_dir};

#[test]
fn js_ts_catch_blocks_avoid_false_positives() {
    let root = temp_dir("js-catch");
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.anti_gaming\"]\n[codebase]\nchurn = \"off\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("handlers.ts"),
        "\
export const catchAll = {};
export function safePromise(p: Promise<unknown>) {
  return p.catch(() => ({}));
}
export function swallowError(work: () => void) {
  try {
    work();
  } catch (err) {}
}
export function returnsObjectCatch(work: () => void) {
  try {
    work();
  } catch (err) {
    return {};
  }
}
",
    )
    .unwrap();

    let report = analyze_json(&root);
    let messages = issue_messages(&report);
    let swallow_msgs: Vec<_> = messages
        .iter()
        .filter(|m| m.contains("[silent_swallow]"))
        .collect();
    assert_eq!(
        swallow_msgs.len(),
        1,
        "only real empty catch block should be flagged, not catchAll or .catch(): {swallow_msgs:?}"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn architecture_config_validation_rejects_invalid_values_and_updates_provenance() {
    let root = temp_dir("arch-validation");
    std::fs::write(root.join("app.py"), "def ok():\n    return 1\n").unwrap();

    for (label, bad_toml, expected_err) in [
        (
            "duplicate rule name",
            "version = 2\n[[architecture.layers]]\nname = 'dup'\nfrom = ['lib/**']\nforbid-import = ['skills']\n[[architecture.capabilities]]\nname = 'dup'\nowner-paths = ['src/**']\nforbid-calls = ['raw']\n",
            "duplicate architecture rule name",
        ),
        (
            "layer without constraints",
            "version = 2\n[[architecture.layers]]\nname = 'l'\nfrom = ['lib/**']\n",
            "must declare `forbid-import` or `forbid-call`",
        ),
        (
            "capability without owner-paths",
            "version = 2\n[[architecture.capabilities]]\nname = 'c'\nforbid-calls = ['raw']\n",
            "must declare at least one `owner-paths` glob",
        ),
    ] {
        std::fs::write(root.join("reforge.toml"), bad_toml).unwrap();
        let output = binary()
            .args(["analyze", root.to_str().unwrap(), "--output", "json"])
            .output()
            .unwrap();
        assert!(
            !output.status.success(),
            "expected config failure for {label}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected_err),
            "expected '{expected_err}' for {label}, got: {stderr}"
        );
    }

    // Valid [architecture] edits must change policy_digest and ArchitectureContract evaluation_digest.
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = ['reforge.codebase.architecture_contract']\n[codebase]\nchurn = 'off'\n[[architecture.layers]]\nname = 'l1'\nfrom = ['lib/**']\nforbid-import = ['skills']\n",
    )
    .unwrap();
    let report_a = analyze_json(&root);

    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = ['reforge.codebase.architecture_contract']\n[codebase]\nchurn = 'off'\n[[architecture.layers]]\nname = 'l1'\nfrom = ['lib/**']\nforbid-import = ['routes']\n",
    )
    .unwrap();
    let report_b = analyze_json(&root);

    assert_ne!(
        report_a["provenance"]["analyses"]["codebase"]["policy_digest"],
        report_b["provenance"]["analyses"]["codebase"]["policy_digest"]
    );
    assert_ne!(
        report_a["provenance"]["rules"]["reforge.codebase.architecture_contract"]["evaluation_digest"],
        report_b["provenance"]["rules"]["reforge.codebase.architecture_contract"]["evaluation_digest"]
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn comment_stripping_and_decorator_trait_exemptions_prevent_false_positives() {
    let root = temp_dir("edge-precision");
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::write(
        root.join("reforge.toml"),
        r#"version = 2
[rules]
enable = [
  "reforge.codebase.anti_gaming",
  "reforge.codebase.architecture_contract",
]
[codebase]
churn = "off"

[[architecture.layers]]
name = "lib-clean"
from = ["lib/**"]
forbid-import = ["skills"]
forbid-call = ["forbidden_fn"]
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("lib/safe.py"),
        "\
# from skills.helper import run
def explain():
    return 'forbidden_fn() mentioned only in string'
",
    )
    .unwrap();
    std::fs::write(
        root.join("props.py"),
        "\
class Box:
    @property
    def current_value(self):
        return self._load_value()
",
    )
    .unwrap();
    std::fs::write(
        root.join("display.rs"),
        "\
struct Wrapper(String);
impl std::fmt::Display for Wrapper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
",
    )
    .unwrap();

    let report = analyze_json(&root);
    let messages = issue_messages(&report);
    assert!(
        !messages.iter().any(|m| m.contains("lib-clean")),
        "comments and string literals must not trigger forbid-import or forbid-call: {messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("[trivial_wrapper]")),
        "@property and Rust impl Trait methods must not trigger trivial_wrapper: {messages:?}"
    );

    std::fs::remove_dir_all(root).unwrap();
}
