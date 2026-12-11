mod common;

use common::{analyze_json, binary, issue_messages, temp_dir};

#[test]
fn cli_flag_single_word_dest_override_and_comment_isolation() {
    let root = temp_dir("cli-flags");
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.ignored_boundary_input\"]\n[codebase]\nchurn = \"off\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("cli.py"),
        "\
import argparse
def main():
    p = argparse.ArgumentParser()
    p.add_argument('--timeout')
    p.add_argument('--retries')
    p.add_argument('--foo', dest='custom_target')
    p.add_argument('--bar', dest='real_target')
    # Mention custom_target and timeout only in comments and strings:
    note = 'custom_target timeout'
    args = p.parse_args()
    return (args.retries, args.real_target, note)
",
    )
    .unwrap();

    let report = analyze_json(&root);
    let messages = issue_messages(&report);
    assert!(
        messages.iter().any(|m| m.contains("--timeout")),
        "single-word unused flag --timeout must be detected: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("--foo") && m.contains("custom_target")),
        "dest-overridden unused flag --foo must be detected despite comments/strings: {messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("--retries")),
        "used single-word flag --retries must not be flagged: {messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("--bar")),
        "used dest flag --bar must not be flagged: {messages:?}"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn js_ts_routes_avoid_write_bleed_false_middleware_and_catch_false_positives() {
    let root = temp_dir("js-routes");
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.deviant_entry_guard\", \"reforge.codebase.anti_gaming\"]\n[codebase]\nchurn = \"off\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("routes.ts"),
        "\
router.get('/items', async (req, res) => {
  return res.json([]);
});
router.post('/items/a', requireAuth, async (req, res) => {
  db.query('INSERT INTO items (name) VALUES ($1)');
  return res.json({ ok: true });
});
router.post('/items/b', requireAuth, async (req, res) => {
  return res.json({ ok: true });
});
router.post('/items/c', requireAuth, async (req, res) => {
  return res.json({ ok: true });
});
router.post('/items/unprotected', async (req, res) => {
  return res.json({ ok: true });
});
",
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
    assert!(
        !messages
            .iter()
            .any(|m| m.contains("GET /items") && m.contains("database write")),
        "adjacent POST write must not bleed into GET /items: {messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("`async`")),
        "async keyword must not be misread as middleware guard: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("/items/unprotected") && m.contains("requireAuth")),
        "unprotected POST must report missing requireAuth: {messages:?}"
    );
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
fn python_multiline_decorator_guards_and_same_file_schema_resolution() {
    let root = temp_dir("py-decorators");
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.deviant_entry_guard\", \"reforge.codebase.ignored_boundary_input\"]\n[codebase]\nchurn = \"off\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("routes_a.py"),
        "\
class CreateRequest(BaseModel):
    name: str
    amount: int

@router.post(
    '/a',
    dependencies=[Depends(require_auth)],
)
@login_required
def create_a(payload: CreateRequest):
    return {'name': payload.name, 'amount': payload.amount}

@router.post('/b', dependencies=[Depends(require_auth)])
@login_required
def create_b():
    return 1

@router.post('/c', dependencies=[Depends(require_auth)])
@login_required
def create_c():
    return 2

@router.post('/d')
def create_d():
    return 3
",
    )
    .unwrap();
    std::fs::write(
        root.join("routes_b.py"),
        "\
class CreateRequest(BaseModel):
    title: str
    unused_note: str

@router.post('/e', dependencies=[Depends(require_auth)])
@login_required
def create_e(payload: CreateRequest):
    return {'title': payload.title}
",
    )
    .unwrap();

    let report = analyze_json(&root);
    let messages = issue_messages(&report);
    assert!(
        !messages.iter().any(|m| m.contains("create_a")),
        "create_a uses all same-file CreateRequest fields and has multiline guards: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("create_e") && m.contains("unused_note")),
        "create_e must resolve same-file CreateRequest and flag unused_note: {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("create_d")
            && (m.contains("Depends(require_auth)") || m.contains("@login_required"))),
        "create_d must report missing decorator guard from multiline/stacked siblings: {messages:?}"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn architecture_config_validation_rejects_invalid_values_and_updates_provenance() {
    let root = temp_dir("arch-validation");
    std::fs::write(root.join("app.py"), "def ok():\n    return 1\n").unwrap();

    for (label, bad_toml, expected_err) in [
        (
            "invalid owner op",
            "version = 2\n[[architecture.owners]]\nname = 'o'\nresource = 'sql_table:t'\nops = ['writes']\nallowed = ['a/**']\n",
            "expected `read` or `write`",
        ),
        (
            "invalid effect forbid",
            "version = 2\n[[architecture.effects]]\nname = 'e'\nentry = 'http:GET'\nforbid = ['db-write']\n",
            "expected `db_write`, `file_write`, or `any_write`",
        ),
        (
            "invalid effect entry",
            "version = 2\n[[architecture.effects]]\nname = 'e'\nentry = 'http:FOO'\nforbid = ['db_write']\n",
            "invalid http selector",
        ),
        (
            "duplicate rule name",
            "version = 2\n[[architecture.layers]]\nname = 'dup'\nfrom = ['lib/**']\nforbid-import = ['skills']\n[[architecture.effects]]\nname = 'dup'\nentry = 'http:GET'\nforbid = ['db_write']\n",
            "duplicate architecture rule name",
        ),
        (
            "empty require-guard",
            "version = 2\n[[architecture.effects]]\nname = 'e'\nentry = 'http:GET'\nrequire-guard = ['']\n",
            "empty `require-guard`",
        ),
        (
            "layer without constraints",
            "version = 2\n[[architecture.layers]]\nname = 'l'\nfrom = ['lib/**']\n",
            "must declare `forbid-import` or `forbid-call`",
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
fn vocabulary_urls_comment_stripping_and_decorator_trait_exemptions() {
    let root = temp_dir("edge-precision");
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::write(
        root.join("reforge.toml"),
        r#"version = 2
[rules]
enable = [
  "reforge.codebase.vocabulary_drift",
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
        root.join("urls_a.py"),
        "API_ENDPOINT = \"https://alpha.example/v1\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("urls_b.py"),
        "API_ENDPOINT = \"https://beta.example/v1\"\n",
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

    let map_out = binary()
        .args(["map", root.to_str().unwrap(), "--output", "json"])
        .output()
        .unwrap();
    assert!(
        map_out.status.success(),
        "{}",
        String::from_utf8_lossy(&map_out.stderr)
    );
    let map_json: serde_json::Value = serde_json::from_slice(&map_out.stdout).unwrap();
    let conflicts = map_json["constant_conflicts"].as_array().unwrap();
    assert_eq!(
        conflicts.len(),
        1,
        "expected URL constant conflict: {conflicts:?}"
    );
    let rendered = conflicts[0].to_string();
    assert!(
        rendered.contains("https://alpha.example/v1")
            && rendered.contains("https://beta.example/v1"),
        "URL constant values must not be truncated at //: {rendered}"
    );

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
