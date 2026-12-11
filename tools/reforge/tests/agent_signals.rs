mod common;

use common::{analyze_json, binary, commit_all, init_git, temp_dir};

#[test]
fn vocabulary_drift_detects_overlapping_status_sets_and_suggests_reuse() {
    let root = temp_dir("vocab");
    init_git(&root);
    std::fs::create_dir_all(root.join("shared")).unwrap();
    std::fs::create_dir_all(root.join("workers")).unwrap();
    std::fs::write(
        root.join("shared/states.py"),
        "TERMINAL_STATES = {\"completed\", \"failed\", \"cancelled\", \"timed_out\"}\n",
    )
    .unwrap();
    commit_all(&root, "baseline");

    std::fs::write(
        root.join("workers/poller.py"),
        "DONE_STATUSES = {\"completed\", \"failed\", \"cancelled\", \"aborted\"}\n",
    )
    .unwrap();

    let output = binary()
        .args([
            "check",
            root.to_str().unwrap(),
            "--rule",
            "reforge.codebase.vocabulary_drift",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        parsed["findings"][0]["rule"],
        "reforge.codebase.vocabulary_drift"
    );
    assert_eq!(
        parsed["findings"][0]["reuse_candidates"][0]["path"],
        "shared/states.py"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn split_resource_ownership_detects_multi_module_sql_writes_and_state_readers() {
    let root = temp_dir("resource");
    std::fs::create_dir_all(root.join("domain")).unwrap();
    std::fs::create_dir_all(root.join("routes")).unwrap();
    std::fs::create_dir_all(root.join("audit")).unwrap();
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.split_resource_ownership\"]\n[codebase]\nchurn = \"off\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("domain/records.py"),
        "def save_record(cur, pid):\n    cur.execute(\"UPDATE records SET status = 'approved' WHERE id = %s\", (pid,))\n    data = open('local-state.json').read()\n    return data\n",
    )
    .unwrap();
    std::fs::write(
        root.join("routes/approvals.py"),
        "def force_save(cur, pid):\n    cur.execute(\"UPDATE records SET status = 'approved' WHERE id = %s\", (pid,))\n    data = open('local-state.json').read()\n    return data\n",
    )
    .unwrap();
    std::fs::write(
        root.join("audit/reader.py"),
        "def inspect():\n    return open('local-state.json').read()\n",
    )
    .unwrap();

    let report = analyze_json(&root);
    let messages = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|iss| iss["evidence"].as_array().unwrap())
        .map(|ev| ev["message"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(
        messages.iter().any(|m| m.contains("sql_table:records")),
        "expected sql_table:records split write, got {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("local-state.json")),
        "expected local-state.json split read, got {messages:?}"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ignored_boundary_input_catches_unused_cli_and_schema_fields_but_skips_forwarded() {
    let root = temp_dir("ignored-input");
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.ignored_boundary_input\"]\n[codebase]\nchurn = \"off\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("cli.py"),
        "import argparse\ndef main():\n    p = argparse.ArgumentParser()\n    p.add_argument('--active-flag')\n    p.add_argument('--orphan-knob')\n    args = p.parse_args()\n    return args.active_flag\n",
    )
    .unwrap();
    std::fs::write(
        root.join("routes.py"),
        "\
class ProfileRequest(BaseModel):
    reference: str
    display_name: int
    bio: str

@router.post('/profile/update')
def update_profile(payload: ProfileRequest):
    return {'ref': payload.reference}

@router.post('/profile/forward')
def forward_profile(payload: ProfileRequest):
    return process_profile(payload)
",
    )
    .unwrap();

    let report = analyze_json(&root);
    let messages = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|iss| iss["evidence"].as_array().unwrap())
        .map(|ev| ev["message"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();

    assert!(
        messages.iter().any(|m| m.contains("--orphan-knob")),
        "expected unused CLI flag --orphan-knob, got {messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("--active-flag")),
        "active flag should not be flagged"
    );
    assert!(
        messages.iter().any(|m| m.contains("update_profile")
            && m.contains("display_name")
            && m.contains("bio")),
        "expected ignored schema fields on update_profile, got {messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("forward_profile")),
        "forwarding handler must not be flagged"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn deviant_entry_guard_catches_get_write_missing_guard_and_missing_sql_scope() {
    let root = temp_dir("deviant");
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.deviant_entry_guard\"]\n[codebase]\nchurn = \"off\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("routes.py"),
        "\
@router.get('/items')
def list_items(cur):
    return cur.execute('SELECT id FROM items WHERE org_id = %s')

@router.get('/items/{item_id}')
def get_item(cur):
    return cur.execute('SELECT id FROM items WHERE org_id = %s AND id = %s')

@router.get('/items/stats')
def stats_items(cur):
    return cur.execute('SELECT count(*) FROM items WHERE org_id = %s')

@router.get('/items/export')
def export_items(cur):
    cur.execute('INSERT INTO export_log (name) VALUES (%s)')
    return cur.execute('SELECT id FROM items WHERE id = %s')

@router.post('/a')
def create_a(actor=Depends(require_write)):
    return 1

@router.post('/b')
def create_b(actor=Depends(require_write)):
    return 2

@router.post('/c')
def create_c(actor=Depends(require_write)):
    return 3

@router.post('/d')
def create_d():
    return 4
",
    )
    .unwrap();

    let report = analyze_json(&root);
    let messages = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|iss| iss["evidence"].as_array().unwrap())
        .map(|ev| ev["message"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();

    assert!(
        messages
            .iter()
            .any(|m| m.contains("export_items") && m.contains("database write")),
        "expected GET-with-write outlier, got {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("create_d") && m.contains("Depends(require_write)")),
        "expected missing guard outlier on create_d, got {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("items") && m.contains("org_id")),
        "expected missing org_id scope outlier on items, got {messages:?}"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn anti_gaming_catches_line_golf_waiver_silent_swallow_and_trivial_wrapper() {
    let root = temp_dir("gaming");
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.anti_gaming\"]\n[codebase]\nchurn = \"off\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("slop.py"),
        "\
def good_typed(alpha: int, beta: str) -> dict:
    return {'a': alpha, 'b': beta}

def _thin_proxy(value):
    return real_work(value)

def caller(x):
    a = 1; b = 2  # noqa
    try:
        return _thin_proxy(x) + a + b
    except Exception:
        pass
",
    )
    .unwrap();

    let report = analyze_json(&root);
    let messages = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|iss| iss["evidence"].as_array().unwrap())
        .map(|ev| ev["message"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();

    assert!(
        !messages.iter().any(|m| m.contains("good_typed")),
        "normal typed def must not trigger line_golf: {messages:?}"
    );
    assert!(messages.iter().any(|m| m.contains("[line_golf]")));
    assert!(messages.iter().any(|m| m.contains("[unreasoned_waiver]")));
    assert!(messages.iter().any(|m| m.contains("[silent_swallow]")));
    assert!(messages.iter().any(|m| m.contains("[trivial_wrapper]")));

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn architecture_contracts_and_surface_ratchets_enforce_declared_rules() {
    let root = temp_dir("contracts");
    init_git(&root);
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::create_dir_all(root.join("skills")).unwrap();
    std::fs::create_dir_all(root.join("domain")).unwrap();
    std::fs::create_dir_all(root.join("routes")).unwrap();
    std::fs::write(
        root.join("reforge.toml"),
        r#"version = 2
[rules]
enable = ["reforge.codebase.architecture_contract"]
[codebase]
churn = "off"

[[architecture.layers]]
name = "lib-no-skills"
from = ["lib/**"]
forbid-import = ["skills"]

[[architecture.owners]]
name = "records-owner"
resource = "sql_table:records"
ops = ["write"]
allowed = ["domain/**"]

[[architecture.effects]]
name = "get-readonly"
entry = "http:GET"
forbid = ["db_write"]

[architecture.ratchets]
forbid-new-cli-flags = true
forbid-new-env-vars = true
forbid-new-compat-branches = true
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("domain/records.py"),
        "def save_record(cur):\n    cur.execute('UPDATE records SET status = 1 WHERE id = 1')\n",
    )
    .unwrap();
    commit_all(&root, "clean baseline");

    // Introduce layer violation, owner violation, GET-write violation, and ratchet violations in diff.
    std::fs::write(
        root.join("lib/bad.py"),
        "from skills.helper import run\nimport os\ndef load():\n    if os.getenv('SECRET_TOGGLE'):\n        return run()\n    if legacy_mode:\n        return None\n",
    )
    .unwrap();
    std::fs::write(
        root.join("routes/bad_route.py"),
        "@router.get('/oops')\ndef oops(cur):\n    cur.execute('UPDATE records SET status = 2 WHERE id = 1')\n",
    )
    .unwrap();

    let output = binary()
        .args(["check", root.to_str().unwrap(), "--output", "json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let messages = parsed["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();

    assert!(
        messages.iter().any(|m| m.contains("lib-no-skills")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("records-owner")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("get-readonly")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("environment variable")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("compatibility/fallback")),
        "{messages:?}"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn reforge_map_emits_deterministic_markdown_and_json_truth_tables() {
    let root = temp_dir("map");
    std::fs::create_dir_all(root.join("domain")).unwrap();
    std::fs::create_dir_all(root.join("routes")).unwrap();
    std::fs::write(
        root.join("domain/tasks.py"),
        "DEFAULT_TIMEOUT = 30\ndef save(cur):\n    cur.execute('UPDATE tasks SET status = 1')\n",
    )
    .unwrap();
    std::fs::write(
        root.join("routes/tasks.py"),
        "DEFAULT_TIMEOUT = 60\n@router.get('/tasks/export')\ndef export(cur):\n    cur.execute('UPDATE tasks SET status = 2')\n",
    )
    .unwrap();

    let md = binary()
        .args(["map", root.to_str().unwrap(), "--output", "markdown"])
        .output()
        .unwrap();
    assert!(
        md.status.success(),
        "{}",
        String::from_utf8_lossy(&md.stderr)
    );
    let md_text = String::from_utf8(md.stdout).unwrap();
    assert!(md_text.contains("# Reforge Workspace Map"));
    assert!(md_text.contains("sql_table:tasks"));
    assert!(md_text.contains("MULTI-WRITER"));
    assert!(md_text.contains("DEFAULT_TIMEOUT"));

    let json_out = binary()
        .args(["map", root.to_str().unwrap(), "--output", "json"])
        .output()
        .unwrap();
    assert!(json_out.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert_eq!(parsed["summary"]["constant_conflict_count"], 1);
    assert_eq!(parsed["summary"]["flagged_resource_count"], 1);

    std::fs::remove_dir_all(root).unwrap();
}
