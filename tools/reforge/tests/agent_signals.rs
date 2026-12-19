mod common;

use common::{TestWorkspace, binary, finding_messages, issue_messages};

#[test]
fn vocabulary_drift_detects_overlapping_status_sets_and_suggests_reuse() {
    let ws = TestWorkspace::git_repo("vocab");
    ws.write(
        "shared/states.py",
        "TERMINAL_STATES = {\"completed\", \"failed\", \"cancelled\", \"timed_out\"}\n",
    );
    ws.commit_all("baseline");
    ws.write(
        "workers/poller.py",
        "DONE_STATUSES = {\"completed\", \"failed\", \"cancelled\", \"aborted\"}\n",
    );

    let (output, parsed) = ws.check_json(&["--rule", "reforge.codebase.vocabulary_drift"]);
    assert!(!output.status.success());
    assert_eq!(
        parsed["findings"][0]["rule"],
        "reforge.codebase.vocabulary_drift"
    );
    assert_eq!(
        parsed["findings"][0]["reuse_candidates"][0]["path"],
        "shared/states.py"
    );
}

#[test]
fn split_resource_ownership_detects_multi_module_sql_writes_and_state_readers() {
    let ws = TestWorkspace::new("resource");
    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.split_resource_ownership\"]\n[codebase]\nchurn = \"off\"\n",
    );
    ws.write(
        "domain/records.py",
        "def save_record(cur, pid):\n    cur.execute(\"UPDATE records SET status = 'approved' WHERE id = %s\", (pid,))\n    data = open('local-state.json').read()\n    return data\n",
    );
    ws.write(
        "routes/approvals.py",
        "def force_save(cur, pid):\n    cur.execute(\"UPDATE records SET status = 'approved' WHERE id = %s\", (pid,))\n    data = open('local-state.json').read()\n    return data\n",
    );
    ws.write(
        "audit/reader.py",
        "def inspect():\n    return open('local-state.json').read()\n",
    );

    let messages = issue_messages(&ws.analyze_json());
    assert!(
        messages.iter().any(|m| m.contains("sql_table:records")),
        "expected sql_table:records split write, got {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("local-state.json")),
        "expected local-state.json split read, got {messages:?}"
    );
}

#[test]
fn ignored_boundary_input_catches_unused_cli_and_schema_fields_but_skips_forwarded() {
    let ws = TestWorkspace::new("ignored-input");
    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.ignored_boundary_input\"]\n[codebase]\nchurn = \"off\"\n",
    );
    ws.write(
        "cli.py",
        "import argparse\ndef main():\n    p = argparse.ArgumentParser()\n    p.add_argument('--active-flag')\n    p.add_argument('--orphan-knob')\n    args = p.parse_args()\n    return args.active_flag\n",
    );
    ws.write(
        "routes.py",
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
    );

    let messages = issue_messages(&ws.analyze_json());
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
}

#[test]
fn deviant_entry_guard_catches_get_write_missing_guard_and_missing_sql_scope() {
    let ws = TestWorkspace::new("deviant");
    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.deviant_entry_guard\"]\n[codebase]\nchurn = \"off\"\n",
    );
    ws.write(
        "routes.py",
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
    );

    let messages = issue_messages(&ws.analyze_json());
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
}

#[test]
fn anti_gaming_catches_line_golf_waiver_silent_swallow_and_trivial_wrapper() {
    let ws = TestWorkspace::new("gaming");
    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.anti_gaming\"]\n[codebase]\nchurn = \"off\"\n",
    );
    ws.write(
        "slop.py",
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
    );

    let messages = issue_messages(&ws.analyze_json());
    assert!(
        !messages.iter().any(|m| m.contains("good_typed")),
        "normal typed def must not trigger line_golf: {messages:?}"
    );
    assert!(messages.iter().any(|m| m.contains("[line_golf]")));
    assert!(messages.iter().any(|m| m.contains("[unreasoned_waiver]")));
    assert!(messages.iter().any(|m| m.contains("[silent_swallow]")));
    assert!(messages.iter().any(|m| m.contains("[trivial_wrapper]")));
}

#[test]
fn anti_gaming_covers_multilang_line_golf_swallows_waivers_and_fragmented_splits() {
    let ws = TestWorkspace::new("gaming-multilang");
    ws.write(
        "reforge.toml",
        "version = 2\n[rules]\nenable = [\"reforge.codebase.anti_gaming\"]\n[codebase]\nchurn = \"off\"\n",
    );
    ws.write(
        "ui.tsx",
        "\
// @ts-expect-error fix
// @ts-expect-error legacy browser API lacks typing support
export function BadView() {
  const a = 1; const b = 2; const c = 3;
  try { run(); } catch (err) { /* ignore */ }
  try { run(); } catch (err) { void err; }
  try { run(); } catch { /* restricted file URLs deny local storage */ }
  return <aside><div className=\"a\"><h2>Title</h2><span>1</span><input /><select><option>A</option></select></div><p>{a + b + c}</p><button>Clear</button><span>footer</span></aside>;
}
",
    );
    ws.write(
        "engine.rs",
        "\
#[allow(clippy::all)]
pub fn run(res: Result<(), ()>) {
    match res {
        Ok(()) => {}
        Err(_) => {}
    }
    match res {
        Ok(()) => {}
        Err(_) => {} // cleanup failure is safe to discard on shutdown
    }
    let _ = (s1(1), s2(2), s3(3), s4(4), s5(5));
}

fn s1(v: i32) -> i32 { v + 1 }
fn s2(v: i32) -> i32 { v + 2 }
fn s3(v: i32) -> i32 { v + 3 }
fn s4(v: i32) -> i32 { v + 4 }
fn s5(v: i32) -> i32 { v + 5 }
",
    );
    ws.write(
        "vacuous.py",
        "\
def load():
    try:
        return fetch()
    except Exception:
        return []  # ignore
",
    );

    let messages = issue_messages(&ws.analyze_json());
    assert!(
        messages
            .iter()
            .any(|m| m.contains("[line_golf]") && m.contains("semicolon-separated")),
        "expected JS/TS packed statements: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("[line_golf]") && m.contains("compressed single-line JSX")),
        "expected compressed JSX line_golf: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("[unreasoned_waiver]") && m.contains("@ts-expect-error")),
        "expected vacuous @ts-expect-error waiver: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("[unreasoned_waiver]") && m.contains("clippy::all")),
        "expected blanket clippy::all waiver: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("[silent_swallow]") && m.contains("void err")),
        "expected JS no-op catch swallow: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("[silent_swallow]") && m.contains("Rust `Err(_)`")),
        "expected Rust Err(_) swallow: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("[silent_swallow]") && m.contains("return []")),
        "expected Python vacuous-comment swallow: {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("[fragmented_split]")),
        "expected fragmented_split detection: {messages:?}"
    );
    assert_eq!(
        messages
            .iter()
            .filter(|m| m.contains("Rust `Err(_)`"))
            .count(),
        1,
        "substantive comment on Rust Err(_) must not trigger silent_swallow: {messages:?}"
    );
    assert_eq!(
        messages
            .iter()
            .filter(|m| m.contains("@ts-expect-error"))
            .count(),
        1,
        "substantive @ts-expect-error reason must not trigger unreasoned_waiver: {messages:?}"
    );
}

#[test]
fn architecture_contracts_and_surface_ratchets_enforce_declared_rules() {
    let ws = TestWorkspace::git_repo("contracts");
    ws.write(
        "reforge.toml",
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
    );
    ws.write(
        "domain/records.py",
        "def save_record(cur):\n    cur.execute('UPDATE records SET status = 1 WHERE id = 1')\n",
    );
    ws.commit_all("clean baseline");

    // Introduce layer violation, owner violation, GET-write violation, and ratchet violations in diff.
    ws.write(
        "lib/bad.py",
        "from skills.helper import run\nimport os\ndef load():\n    if os.getenv('SECRET_TOGGLE'):\n        return run()\n    if legacy_mode:\n        return None\n",
    );
    ws.write(
        "routes/bad_route.py",
        "@router.get('/oops')\ndef oops(cur):\n    cur.execute('UPDATE records SET status = 2 WHERE id = 1')\n",
    );

    let (output, parsed) = ws.check_json(&[]);
    assert!(!output.status.success());
    let messages = finding_messages(&parsed);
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
}

#[test]
fn reforge_map_emits_deterministic_markdown_and_json_truth_tables() {
    let ws = TestWorkspace::new("map");
    ws.write(
        "domain/tasks.py",
        "DEFAULT_TIMEOUT = 30\ndef save(cur):\n    cur.execute('UPDATE tasks SET status = 1')\n",
    );
    ws.write(
        "routes/tasks.py",
        "DEFAULT_TIMEOUT = 60\n@router.get('/tasks/export')\ndef export(cur):\n    cur.execute('UPDATE tasks SET status = 2')\n",
    );

    let md = binary()
        .args(["map", ws.to_str().unwrap(), "--output", "markdown"])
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

    let (json_out, parsed) = ws.map_json();
    assert!(json_out.status.success());
    assert_eq!(parsed["summary"]["constant_conflict_count"], 1);
    assert_eq!(parsed["summary"]["flagged_resource_count"], 1);
}
