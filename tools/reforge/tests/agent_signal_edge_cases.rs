mod common;

use common::{analyze_json, binary, issue_messages, temp_dir};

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

#[test]
fn sql_delete_is_single_write_and_read_only_execute_is_not_any_write() {
    let root = temp_dir("sql-effects");
    std::fs::write(
        root.join("reforge.toml"),
        r#"version = 2
[rules]
enable = ["reforge.codebase.architecture_contract"]
[codebase]
churn = "off"
[[architecture.effects]]
name = "get-readonly"
entry = "http:GET"
forbid = ["any_write"]
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("routes.py"),
        "\
@router.get('/items')
def list_items(cur):
    return cur.execute('SELECT * FROM items WHERE org_id = %s')
",
    )
    .unwrap();
    std::fs::write(
        root.join("purge.py"),
        "def purge(cur):\n    cur.execute('DELETE FROM items WHERE id = %s')\n",
    )
    .unwrap();

    let report = analyze_json(&root);
    let messages = issue_messages(&report);
    assert!(
        !messages.iter().any(|m| m.contains("get-readonly")),
        "SELECT-only GET route must not be reported as any_write: {messages:?}"
    );

    let map_out = binary()
        .args(["map", root.to_str().unwrap(), "--output", "json"])
        .output()
        .unwrap();
    assert!(map_out.status.success());
    let map_json: serde_json::Value = serde_json::from_slice(&map_out.stdout).unwrap();
    let items = map_json["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["resource"] == "sql_table:items")
        .expect("sql_table:items should be mapped");
    let writers = items["writers"].as_array().unwrap();
    let readers = items["readers"].as_array().unwrap();
    assert!(
        writers
            .iter()
            .any(|value| value.as_str() == Some("purge.py")),
        "DELETE should register as a writer: {items}"
    );
    assert!(
        !readers
            .iter()
            .any(|value| value.as_str() == Some("purge.py")),
        "DELETE FROM must not also register as a read: {items}"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sql_insert_with_scope_column_is_not_flagged_as_missing_scope() {
    let root = temp_dir("sql-insert-scope");
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.deviant_entry_guard\"]\n[codebase]\nchurn = \"off\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("routes")).unwrap();
    std::fs::write(
        root.join("routes/loose.py"),
        "\
@router.get('/items/loose')
def loose_items(cur):
    return cur.execute('SELECT id FROM items WHERE id = %s')
",
    )
    .unwrap();
    std::fs::write(
        root.join("routes/strict.py"),
        "\
@router.get('/items/a')
def list_a(cur):
    return cur.execute('SELECT id FROM items WHERE org_id = %s')

@router.get('/items/b')
def list_b(cur):
    return cur.execute('SELECT id FROM items WHERE org_id = %s')

@router.get('/items/c')
def list_c(cur):
    return cur.execute('SELECT id FROM items WHERE org_id = %s')

@router.post('/items')
def create_item(cur):
    return cur.execute('INSERT INTO items (org_id, name) VALUES (%s, %s)')
",
    )
    .unwrap();

    let report = analyze_json(&root);
    let paths = report["issues"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|issue| issue["evidence"].as_array().unwrap())
        .filter(|evidence| {
            evidence["message"]
                .as_str()
                .unwrap()
                .contains("majority scope column `org_id`")
        })
        .flat_map(|evidence| evidence["locations"].as_array().unwrap())
        .filter_map(|location| location["path"].as_str())
        .collect::<Vec<_>>();
    assert!(
        !paths.is_empty(),
        "expected a scope-column outlier in routes/loose.py"
    );
    assert!(
        paths.iter().all(|path| *path == "routes/loose.py"),
        "INSERT that writes org_id must not be flagged as missing scope: {paths:?}"
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ignored_boundary_input_respects_field_boundaries_and_not_exponent_forwarding() {
    let root = temp_dir("ignored-field-boundaries");
    std::fs::write(
        root.join("reforge.toml"),
        "version = 2\n[rules]\nenable = [\"reforge.codebase.ignored_boundary_input\"]\n[codebase]\nchurn = \"off\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("routes.py"),
        "\
class ProfileRequest(BaseModel):
    id: str
    name: str
    label: str

@router.post('/profile/update')
def update_profile(payload: ProfileRequest):
    return {'label': payload.label, 'ident': payload.identifier}

@router.post('/profile/math')
def math_profile(payload: ProfileRequest):
    return 2 ** payload.label
",
    )
    .unwrap();

    let report = analyze_json(&root);
    let messages = issue_messages(&report);
    let update_message = messages
        .iter()
        .find(|message| message.contains("update_profile"))
        .unwrap_or_else(|| panic!("expected ignored fields for update_profile: {messages:?}"));
    assert!(
        update_message.contains("id, name"),
        "payload.identifier must not mark field id as used: {update_message}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("math_profile")),
        "2 ** payload must not look like **payload forwarding: {messages:?}"
    );

    std::fs::remove_dir_all(root).unwrap();
}
