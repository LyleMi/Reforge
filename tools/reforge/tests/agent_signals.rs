mod common;

use common::{TestWorkspace, finding_messages, issue_messages};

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

[architecture.ratchets]
forbid-new-cli-flags = true
forbid-new-env-vars = true
forbid-new-compat-branches = true
"#,
    );
    ws.write("skills/helper.py", "def run():\n    return 1\n");
    ws.commit_all("clean baseline");

    // Introduce layer violation and ratchet violations in diff.
    ws.write(
        "lib/bad.py",
        "from skills.helper import run\nimport os\ndef load():\n    if os.getenv('SECRET_TOGGLE'):\n        return run()\n    if legacy_mode:\n        return None\n",
    );

    let (output, parsed) = ws.check_json(&[]);
    assert!(!output.status.success());
    let messages = finding_messages(&parsed);
    assert!(
        messages.iter().any(|m| m.contains("lib-no-skills")),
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
