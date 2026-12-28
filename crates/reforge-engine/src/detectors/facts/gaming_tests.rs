use super::*;

#[test]
fn go_for_if_and_ts_generics_do_not_trigger_line_golf_false_positives() {
    let root = Path::new(".");
    let go_src = SourceFile::new(
        "src/worker.go",
        r#"
package worker

func run(items []string) error {
	for i := 0; i < len(items); i++ {
		if value, err := loadConfigurationRecordByIdentifier(items[i]); err != nil {
			return err
		} else if fallback, err := resolveFallbackConfigurationRecord(items[i]); err != nil {
			return err
		} else {
			_ = value
			_ = fallback
		}
	}
	switch mode := resolveMode(); mode {
	default:
		return nil
	}
}

func golf() {
	a := 1; b := 2; c := 3
	_ = a + b + c
}
"#,
    );
    let ts_src = SourceFile::new(
        "src/types.ts",
        r#"
export function transform(input: Record<string, Map<string, Array<Promise<Result<FirstItem, SecondItem>>>>>, extra: Partial<Readonly<Record<string, Set<number>>>>): Promise<Map<string, Array<FirstItem>>> {
  return Promise.resolve(new Map());
}
"#,
    );
    let tsx_src = SourceFile::new(
        "src/Table.tsx",
        r#"
export function useTable<T extends Record<string, unknown>>(rows: ReadonlyArray<Map<string, Set<Promise<Result<T, Error>>>>>): Record<string, Array<Partial<T>>> {
  const html = "<div><span><b><i><u><em>long embedded html string that exceeds one hundred sixty characters easily inside a quoted literal without being jsx</em></u></i></b></span></div>";
  return { html: [] };
}
export function BadCompact() {
  return <section><header><h1>Dashboard Title</h1><nav><a href="/home">Home</a><span>Status</span></nav></header><main><p>Details</p><button>Save Changes</button><span>Footer</span></main></section>;
}
"#,
    );
    let sources = vec![go_src, ts_src, tsx_src];
    let facts = extract_workspace_facts(root, &[], &sources);
    let golf: Vec<_> = facts
        .gaming
        .iter()
        .filter(|g| g.kind == gaming::GamingKind::LineGolf)
        .collect();

    assert_eq!(
        golf.iter().filter(|g| g.path == "src/worker.go").count(),
        1,
        "only true Go packed statements should fire line_golf, not for/if/switch headers: {golf:#?}"
    );
    assert!(
        golf.iter().all(|g| g.path != "src/types.ts"),
        "TS nested generics in .ts must not trigger JSX line_golf: {golf:#?}"
    );
    assert_eq!(
        golf.iter().filter(|g| g.path == "src/Table.tsx").count(),
        1,
        "only real compressed JSX in .tsx should fire, not generics or quoted HTML strings: {golf:#?}"
    );
}

#[test]
fn rust_silent_swallow_catches_discarded_results_without_flagging_benign_patterns() {
    let root = Path::new(".");
    let rust_src = SourceFile::new(
        "src/swallows.rs",
        r#"
struct TempFile { path: String }
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        close_handle().ok();
    }
}

pub fn bad_patterns(res: Result<(), ()>) {
    let _ = fallible_write();
    persist_record().ok();
    match res {
        Ok(()) => {}
        Err(_e) => {}
    }
    if let Ok(_) = attempt_sync() {}
}

pub fn benign_patterns(tx: Sender<i32>, map: &mut Map<i32, i32>) -> Result<(), ()> {
    let _ = tx.send(1);
    tx.try_send(2).ok();
    let _ = map.insert(1, 2);
    let _ = writeln!(buf, "hello");
    let _ = fallible_write()?;
    let _ = fallible_write(); // best-effort cache warmup is safe to discard
    if let Ok(val) = attempt_sync() {
        consume(val);
    }
    Ok(())
}
"#,
    );
    let facts = extract_workspace_facts(root, &[], &[rust_src]);
    let swallows: Vec<_> = facts
        .gaming
        .iter()
        .filter(|g| g.kind == gaming::GamingKind::SilentSwallow)
        .collect();

    assert_eq!(
        swallows.len(),
        4,
        "expected exactly 4 silent swallows (let _ =, .ok();, Err(_e), if let Ok(_)): {swallows:#?}"
    );
}

#[test]
fn waivers_catch_specific_rust_allows_and_honor_java_preceding_and_inline_rationale() {
    let root = Path::new(".");
    let rust_src = SourceFile::new(
        "src/allows.rs",
        r#"
#[allow(dead_code)]
fn unreasoned_dead() {}

#[allow(clippy::too_many_arguments)]
fn unreasoned_args() {}

#[allow(clippy::cognitive_complexity)]
fn unreasoned_complex() {}

#[allow(dead_code, reason = "retained for cross-crate serialization schema compatibility")]
fn reasoned_attr() {}

// Required by external C FFI callback signature stability.
#[allow(clippy::too_many_arguments)]
fn reasoned_preceding() {}
"#,
    );
    let java_src = SourceFile::new(
        "src/Codec.java",
        r#"
public class Codec {
    // Type erasure requires unchecked cast after explicit runtime class check.
    @SuppressWarnings("unchecked")
    public Object decodePreceding(Object value) { return value; }

    @SuppressWarnings("unchecked") // runtime token tag guarantees safe cast here
    public Object decodeInline(Object value) { return value; }

    @SuppressWarnings("all")
    public Object unreasonedBlanket(Object value) { return value; }
}
"#,
    );
    let facts = extract_workspace_facts(root, &[], &[rust_src, java_src]);
    let waivers: Vec<_> = facts
        .gaming
        .iter()
        .filter(|g| g.kind == gaming::GamingKind::UnreasonedWaiver)
        .collect();

    assert_eq!(
        waivers.iter().filter(|w| w.path == "src/allows.rs").count(),
        3,
        "expected 3 unreasoned Rust allows (dead_code, too_many_arguments, cognitive_complexity): {waivers:#?}"
    );
    assert_eq!(
        waivers
            .iter()
            .filter(|w| w.path == "src/Codec.java")
            .count(),
        1,
        "Java @SuppressWarnings with preceding or same-line rationale must not be flagged: {waivers:#?}"
    );
}

#[test]
fn wrappers_allow_clean_helpers_delegation_generics_test_callers_and_catch_java_csharp_php() {
    let root = Path::new(".");
    let clean_rust = SourceFile::new(
        "src/clean.rs",
        r#"
struct Service { inner: Inner }
impl Service {
    fn delegate(&self, x: i32) -> i32 {
        self.inner.process(x)
    }
}
fn parse_config(raw: &str) -> Config {
    parse_typed::<Config>(raw)
}
fn tested_wrapper(x: i32) -> i32 {
    real_compute(x)
}
pub fn run(s: &Service, raw: &str, x: i32) -> i32 {
    let cfg = parse_config(raw);
    let a = h1(x) + h2(x) + h3(x) + h4(x) + h5(x);
    s.delegate(a) + tested_wrapper(x) + cfg.value
}
fn h1(v: i32) -> i32 {
    let step = v + 1;
    if step > 10 { step * 2 } else { step }
}
fn h2(v: i32) -> i32 {
    let step = v + 2;
    if step > 10 { step * 2 } else { step }
}
fn h3(v: i32) -> i32 {
    let step = v + 3;
    if step > 10 { step * 2 } else { step }
}
fn h4(v: i32) -> i32 {
    let step = v + 4;
    if step > 10 { step * 2 } else { step }
}
fn h5(v: i32) -> i32 {
    let step = v + 5;
    if step > 10 { step * 2 } else { step }
}
"#,
    );
    let test_callers = SourceFile::new(
        "tests/clean_tests.rs",
        r#"
#[test]
fn exercises_wrapper() {
    assert_eq!(tested_wrapper(1), 1);
    assert_eq!(tested_wrapper(2), 2);
}
"#,
    );
    let java_src = SourceFile::new(
        "src/Worker.java",
        r#"
class Worker {
    public int run(int x) { return javaForwardWork(x); }
    private int javaForwardWork(int x) { return realWork(x); }
}
"#,
    );
    let csharp_src = SourceFile::new(
        "src/Worker.cs",
        r#"
class Worker {
    public int Run(int x) => CSharpForwardWork(x);
    private int CSharpForwardWork(int x) => RealWork(x);
}
"#,
    );
    let php_src = SourceFile::new(
        "src/Worker.php",
        r#"<?php
class Worker {
    public function run(int $x): int { return $this->phpForwardWork($x); }
    private function phpForwardWork(int $x): int { return realWork($x); }
}
"#,
    );
    let sources = vec![clean_rust, test_callers, java_src, csharp_src, php_src];
    let parsed = crate::detectors::similarity::parse_source_files(&sources).unwrap();
    let facts = extract_workspace_facts(root, &parsed, &sources);

    assert!(
        facts.gaming.iter().all(|g| g.path != "src/clean.rs"),
        "clean helpers, delegation, generic specialization, and test-covered wrapper must not be flagged: {:#?}",
        facts.gaming
    );
    for (path, symbol) in [
        ("src/Worker.java", "javaForwardWork"),
        ("src/Worker.cs", "CSharpForwardWork"),
        ("src/Worker.php", "phpForwardWork"),
    ] {
        assert!(
            facts.gaming.iter().any(|g| g.path == path
                && g.kind == gaming::GamingKind::TrivialWrapper
                && g.symbol.as_deref() == Some(symbol)),
            "expected trivial_wrapper for {path}:{symbol}, got: {:#?}",
            facts.gaming
        );
    }
}

#[test]
fn resources_preserve_state_file_subpaths_and_extract_multiple_sql_tables() {
    let root = Path::new(".");
    let a = SourceFile::new(
        "svc_a/store.py",
        r#"
def save():
    open("svc_a/config.json", "w").write("{}")
def query(cur):
    cur.execute("SELECT o.id FROM orders o JOIN customers c ON o.cid = c.id LEFT JOIN invoices i ON i.oid = o.id WHERE o.org_id = %s")
    cur.execute("SELECT * FROM accounts, ledgers WHERE accounts.id = ledgers.account_id")
"#,
    );
    let b = SourceFile::new(
        "svc_b/store.py",
        r#"
def save():
    open("svc_b/config.json", "w").write("{}")
"#,
    );
    let facts = extract_workspace_facts(root, &[], &[a, b]);
    let state_files: Vec<&str> = facts
        .resources
        .iter()
        .filter(|r| r.kind == ResourceKind::StateFile)
        .map(|r| r.name.as_str())
        .collect();
    assert!(
        state_files.contains(&"svc_a/config.json"),
        "{state_files:?}"
    );
    assert!(
        state_files.contains(&"svc_b/config.json"),
        "{state_files:?}"
    );
    assert!(
        !state_files.contains(&"config.json"),
        "distinct service paths must not collapse to basename: {state_files:?}"
    );

    let sql_tables: BTreeSet<&str> = facts
        .resources
        .iter()
        .filter(|r| r.kind == ResourceKind::SqlTable)
        .map(|r| r.name.as_str())
        .collect();
    for expected in ["orders", "customers", "invoices", "accounts", "ledgers"] {
        assert!(
            sql_tables.contains(expected),
            "expected SQL table `{expected}` from multi-table query, got: {sql_tables:?}"
        );
    }
}

#[test]
fn vocabulary_extracts_ast_collections_across_go_java_csharp_kotlin_php_and_ruby() {
    let root = Path::new(".");
    let sources = vec![
        SourceFile::new(
            "src/statuses.go",
            "package s\nvar OrderStates = []string{\"pending\", \"approved\", \"rejected\", \"cancelled\"}\n",
        ),
        SourceFile::new(
            "src/Statuses.java",
            "class Statuses { static final String[] STATES = new String[]{\"pending\", \"approved\", \"rejected\", \"cancelled\"}; }\n",
        ),
        SourceFile::new(
            "src/Statuses.cs",
            "class Statuses { static readonly string[] States = new[] { \"pending\", \"approved\", \"rejected\", \"cancelled\" }; }\n",
        ),
        SourceFile::new(
            "src/Statuses.kt",
            "val orderStates = setOf(\"pending\", \"approved\", \"rejected\", \"cancelled\")\n",
        ),
        SourceFile::new(
            "src/statuses.php",
            "<?php\n$order_states = [\"pending\", \"approved\", \"rejected\", \"cancelled\"];\n",
        ),
        SourceFile::new(
            "src/statuses.rb",
            "ORDER_STATES = [\"pending\", \"approved\", \"rejected\", \"cancelled\"]\n",
        ),
    ];
    let parsed = crate::detectors::similarity::parse_source_files(&sources).unwrap();
    assert_eq!(parsed.len(), 6, "all 6 languages should parse cleanly");
    let facts = extract_workspace_facts(root, &parsed, &sources);
    let paths: BTreeSet<&str> = facts.vocabularies.iter().map(|v| v.path.as_str()).collect();
    for expected in [
        "src/statuses.go",
        "src/Statuses.java",
        "src/Statuses.cs",
        "src/Statuses.kt",
        "src/statuses.php",
        "src/statuses.rb",
    ] {
        assert!(
            paths.contains(expected),
            "expected AST vocabulary extracted for {expected}, got: {:#?}",
            facts.vocabularies
        );
    }
}

#[test]
fn boundary_schemas_support_two_space_python_pub_crate_and_multiline_headers() {
    let root = Path::new(".");
    let py_two_space = SourceFile::new(
        "api/py_schema.py",
        "class OrderRequest(BaseModel):\n  item_id: str\n  quantity: int\n  note: str\n",
    );
    let rust_multiline = SourceFile::new(
        "api/rs_schema.rs",
        "pub(crate) struct CreateOrderRequest<T>\nwhere\n    T: Clone,\n{\n    pub(crate) item_id: String,\n    pub quantity: usize,\n    note: T,\n}\n",
    );
    let facts = extract_workspace_facts(root, &[], &[py_two_space, rust_multiline]);
    let py_schema = facts
        .schemas
        .iter()
        .find(|s| s.name == "OrderRequest")
        .expect("2-space Python schema should be extracted");
    assert_eq!(py_schema.fields.len(), 3, "{py_schema:#?}");

    let rs_schema = facts
        .schemas
        .iter()
        .find(|s| s.name == "CreateOrderRequest")
        .expect("pub(crate) multiline Rust schema should be extracted");
    assert_eq!(rs_schema.fields.len(), 3, "{rs_schema:#?}");
}
