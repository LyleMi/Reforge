use super::*;

#[test]
fn relay_requires_all_inclusive_minimums() {
    let files = vec![
        parsed(
            "/project/src/root.py",
            "from first import first\ndef root(x):\n    return first(x)\n",
        ),
        parsed(
            "/project/src/first.py",
            "from second import second\ndef first(x):\n    return second(x)\n",
        ),
        parsed(
            "/project/src/second.py",
            "from third import third\ndef second(x):\n    return third(x)\n",
        ),
        parsed(
            "/project/src/third.py",
            "from fourth import fourth\ndef third(x):\n    return fourth(x)\n",
        ),
        parsed(
            "/project/src/fourth.py",
            "def fourth(x):\n    consumed = x\n",
        ),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &observe_config()).unwrap();
    let detection = scan
        .detections
        .iter()
        .find(|detection| detection.kind == Rule::ExcessiveRelay)
        .unwrap_or_else(|| panic!("missing relay detection: {scan:#?}"));
    let witness = detection.flow_witness.as_ref().unwrap();
    assert_eq!(witness.function_hops, 4);
    assert!(witness.module_hops >= 2);
    assert_eq!(witness.resolution, crate::model::FlowResolution::Exact);
}

#[test]
fn detects_flow_fan_out_with_ordered_witness() {
    let files = vec![
        parsed(
            "/project/src/fanout.py",
            "from one import one\nfrom two import two\nfrom three import three\nfrom four import four\ndef root(value):\n    one(value)\n    two(value)\n    three(value)\n    four(value)\n",
        ),
        parsed("/project/src/one.py", "def one(value):\n    used = value\n"),
        parsed("/project/src/two.py", "def two(value):\n    used = value\n"),
        parsed(
            "/project/src/three.py",
            "def three(value):\n    used = value\n",
        ),
        parsed(
            "/project/src/four.py",
            "def four(value):\n    used = value\n",
        ),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &observe_config()).unwrap();
    let detection = scan
        .detections
        .iter()
        .find(|detection| detection.kind == Rule::FlowFanOut)
        .expect("fan-out should be reported");
    let witness = detection.flow_witness.as_ref().unwrap();
    assert_eq!(witness.source.name, "value");
    assert!(!witness.ordered_steps.is_empty());
    assert!(detection.metrics.iter().any(|metric| {
        metric.name == crate::model::MetricId::FlowSinkCount && metric.value == 4
    }));
}

#[test]
fn max_hops_truncation_is_reported_without_a_speculative_detection() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            "pub fn route(input: String) { crate::middle::one(input); }",
        ),
        parsed(
            "/project/src/middle.rs",
            "pub fn one(value: String) { crate::middle::two(value); } pub fn two(value: String) { crate::transport::send(value); }",
        ),
        parsed(
            "/project/src/transport.rs",
            "pub fn send(value: String) { let _accepted = value; }",
        ),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(1)).unwrap();
    assert!(
        scan.detections
            .iter()
            .all(|detection| detection.kind != Rule::AdapterFlowBypass)
    );
    assert!(scan.summary.truncated_paths > 0);
}

#[test]
fn shorter_conforming_adapter_path_does_not_mask_longer_bypass() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            r#"
pub fn route(input: String) {
    crate::adapters::http::deliver(input.clone());
    crate::wrapper::step_one(input);
}
"#,
        ),
        parsed(
            "/project/src/adapters/http/mod.rs",
            "pub fn deliver(value: String) { crate::transport::send(value); }",
        ),
        parsed(
            "/project/src/wrapper.rs",
            "pub fn step_one(value: String) { step_two(value); } fn step_two(value: String) { crate::transport::send(value); }",
        ),
        parsed("/project/src/transport.rs", ACCEPTING_SINK),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(6)).unwrap();
    assert_eq!(
        scan.detections.len(),
        1,
        "longer bypass path must not be masked by shorter conforming adapter path"
    );
    let detection = &scan.detections[0];
    assert_eq!(detection.kind, Rule::AdapterFlowBypass);
    let witness = detection.flow_witness.as_ref().unwrap();
    assert!(
        witness.conforming_path.is_some(),
        "witness should still report the conforming adapter path"
    );
    assert!(detection.metrics.iter().any(|metric| {
        metric.name == crate::model::MetricId::FlowPolicyConformingPaths && metric.value == 1
    }));
}

#[test]
fn policy_enforces_exact_only_and_excludes_modeled_field_edges() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            r#"
pub struct Envelope { pub body: String }
pub fn via_field(input: Envelope) {
    let body = input.body;
    crate::transport::send(body);
}
pub fn via_exact(input: String) {
    crate::transport::send(input);
}
"#,
        ),
        parsed("/project/src/transport.rs", ACCEPTING_SINK),
    ];
    let scan =
        scan_data_flow_with_ir(Path::new(PROJECT_ROOT), &files, &[], &policy(4), true).unwrap();
    let program = scan.summary.program.as_ref().unwrap();
    assert!(
        program.edges.iter().any(|edge| {
            edge.kind == FlowEdgeKind::FieldRead
                && edge.resolution == crate::model::FlowResolution::Modeled
        }),
        "IR must still record Modeled FieldRead edge"
    );
    assert_eq!(
        scan.detections.len(),
        1,
        "exact-only policy must ignore Modeled FieldRead bypass and only report exact bypass"
    );
    let witness = scan.detections[0].flow_witness.as_ref().unwrap();
    assert_eq!(witness.source.function, "crate::application::via_exact");
    assert_eq!(witness.resolution, crate::model::FlowResolution::Exact);
}

#[test]
fn policy_witness_reports_honest_truncation_when_budget_exhausted() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            r#"
pub fn fast_bypass(input: String) {
    crate::transport::send(input);
}
pub fn deep_bypass(input: String) {
    crate::middle::one(input);
}
"#,
        ),
        parsed(
            "/project/src/middle.rs",
            "pub fn one(v: String) { two(v); } fn two(v: String) { three(v); } fn three(v: String) { four(v); } fn four(v: String) { crate::transport::send(v); }",
        ),
        parsed("/project/src/transport.rs", ACCEPTING_SINK),
    ];
    let mut config = policy(8);
    config.work_budget = 6;
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &config).unwrap();
    assert!(scan.summary.truncated_paths > 0);
    assert_eq!(scan.detections.len(), 1);
    let witness = scan.detections[0].flow_witness.as_ref().unwrap();
    assert!(
        witness.truncated,
        "witness must honestly set truncated = true when policy search truncated paths"
    );
    assert!(!witness.limitations.is_empty());
}

#[test]
fn policy_matches_external_library_sinks_across_languages() {
    // 1. Rust external sinks (`reqwest::get`, `std::fs::write` via `use std::fs`)
    let rust_files = vec![
        parsed(
            "/project/src/application/mod.rs",
            r#"
use std::fs;
pub fn direct_http(url: String) {
    let _ = reqwest::get(url);
}
pub fn via_adapter(url: String) {
    crate::adapters::http::fetch(url);
}
pub fn direct_disk(body: String) {
    let _ = fs::write("out.txt", body);
}
"#,
        ),
        parsed(
            "/project/src/adapters/http/mod.rs",
            "pub fn fetch(url: String) { let _ = reqwest::get(url); }",
        ),
    ];
    let rust_policy = DataFlowConfig {
        max_function_hops: 6,
        boundaries: vec![DataFlowBoundaryConfig {
            name: "external-io".into(),
            language: "rust".into(),
            protected_paths: vec!["src/application".into()],
            adapter_paths: vec!["src/adapters/http".into()],
            sinks: vec![
                DataFlowSinkConfig {
                    path: "*".into(),
                    symbol: "reqwest::get".into(),
                },
                DataFlowSinkConfig {
                    path: "external".into(),
                    symbol: "std::fs::write".into(),
                },
                // Zero matches for an external sink must NOT fail config resolution
                DataFlowSinkConfig {
                    path: "".into(),
                    symbol: "std::process::Command::new".into(),
                },
            ],
            exempt_paths: Vec::new(),
        }],
        ..DataFlowConfig::default()
    };
    let rust_scan =
        scan_data_flow(Path::new(PROJECT_ROOT), &rust_files, &[], &rust_policy).unwrap();
    let mut rust_pairs = rust_scan
        .detections
        .iter()
        .map(|d| {
            let w = d.flow_witness.as_ref().unwrap();
            assert!(
                !w.sink.path.is_empty() && w.sink.path != "*",
                "external sink endpoint must carry canonical call-site file path"
            );
            (w.source.function.as_str(), w.sink.function.as_str())
        })
        .collect::<Vec<_>>();
    rust_pairs.sort_unstable();
    assert_eq!(
        rust_pairs,
        [
            ("crate::application::direct_disk", "std::fs::write"),
            ("crate::application::direct_http", "reqwest::get"),
        ]
    );
    assert!(
        rust_scan.detections.iter().all(|d| d
            .flow_witness
            .as_ref()
            .unwrap()
            .conforming_path
            .is_some()),
        "adapter path calling reqwest::get should be surfaced as conforming_path"
    );

    // 2. JavaScript global `fetch` sink
    let js_files = vec![
        parsed(
            "/project/src/application.js",
            "export function route(url) { return fetch(url); }",
        ),
        parsed(
            "/project/src/adapters/http.js",
            "export function safeFetch(url) { return fetch(url); }",
        ),
    ];
    let js_scan = scan_data_flow(
        Path::new(PROJECT_ROOT),
        &js_files,
        &[],
        &dynamic_policy("javascript", "*", "fetch"),
    )
    .unwrap();
    assert_eq!(js_scan.detections.len(), 1);
    assert_eq!(
        js_scan.detections[0]
            .flow_witness
            .as_ref()
            .unwrap()
            .sink
            .function,
        "fetch"
    );

    // 3. Python aliased module external sink (`import sqlite3 as db; db.connect(dsn)`)
    let py_files = vec![parsed(
        "/project/src/application.py",
        "import sqlite3 as db\ndef route(dsn):\n    return db.connect(dsn)\n",
    )];
    let py_scan = scan_data_flow(
        Path::new(PROJECT_ROOT),
        &py_files,
        &[],
        &dynamic_policy("python", "*", "sqlite3.connect"),
    )
    .unwrap();
    assert_eq!(py_scan.detections.len(), 1);
    assert_eq!(
        py_scan.detections[0]
            .flow_witness
            .as_ref()
            .unwrap()
            .sink
            .function,
        "sqlite3.connect"
    );
}

#[test]
fn test_files_never_poison_production_observe_sources_end_to_end() {
    let rust_files = vec![
        parsed(
            "/project/src/a.rs",
            "pub fn a(x: String) -> String { crate::b::b(x) }",
        ),
        parsed(
            "/project/src/b.rs",
            "pub fn b(x: String) -> String { crate::c::c(x) }",
        ),
        parsed(
            "/project/src/c.rs",
            "pub fn c(x: String) -> String { crate::d::d(x) }",
        ),
        parsed(
            "/project/src/d.rs",
            "pub fn d(x: String) -> String { crate::e::e(x) }",
        ),
        parsed("/project/src/e.rs", "pub fn e(x: String) -> String { x }"),
        parsed(
            "/project/tests/relay_test.rs",
            "fn test_a() { let _ = crate::a::a(String::new()); }",
        ),
    ];
    let rust_scan =
        scan_data_flow(Path::new(PROJECT_ROOT), &rust_files, &[], &observe_config()).unwrap();
    assert!(
        rust_scan
            .detections
            .iter()
            .any(|d| d.kind == Rule::ExcessiveRelay),
        "test file calling crate::a::a must not suppress production ExcessiveRelay detection"
    );
    assert_eq!(rust_scan.summary.functions_analyzed, 5);

    let py_files = vec![
        parsed(
            "/project/src/root.py",
            "from first import first\ndef root(x):\n    return first(x)\n",
        ),
        parsed(
            "/project/src/first.py",
            "from second import second\ndef first(x):\n    return second(x)\n",
        ),
        parsed(
            "/project/src/second.py",
            "from third import third\ndef second(x):\n    return third(x)\n",
        ),
        parsed(
            "/project/src/third.py",
            "from fourth import fourth\ndef third(x):\n    return fourth(x)\n",
        ),
        parsed(
            "/project/src/fourth.py",
            "def fourth(x):\n    consumed = x\n",
        ),
        parsed(
            "/project/tests/test_root.py",
            "from root import root\ndef test_relay():\n    root('seed')\n",
        ),
    ];
    let py_scan =
        scan_data_flow(Path::new(PROJECT_ROOT), &py_files, &[], &observe_config()).unwrap();
    assert!(
        py_scan
            .detections
            .iter()
            .any(|d| d.kind == Rule::ExcessiveRelay),
        "Python test file calling root() must not suppress production ExcessiveRelay detection"
    );
    assert_eq!(py_scan.summary.functions_analyzed, 5);
}

#[test]
fn policy_reports_subgraph_unresolved_edges() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            r#"
pub fn route(input: String) {
    let _ignored = unknown_audit(input.clone());
    crate::transport::send(input);
}
"#,
        ),
        parsed(
            "/project/src/unrelated.rs",
            "pub fn noisy(x: String) { unknown_a(x); unknown_b(x); unknown_c(x); }",
        ),
        parsed("/project/src/transport.rs", ACCEPTING_SINK),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(4)).unwrap();
    assert_eq!(scan.detections.len(), 1);
    let unresolved_metric = scan.detections[0]
        .metrics
        .iter()
        .find(|metric| metric.name == crate::model::MetricId::FlowUnresolvedEdges)
        .expect("missing FlowUnresolvedEdges metric");
    assert_eq!(
        unresolved_metric.value, 1,
        "expected only the 1 unresolved edge in route's subgraph, not unrelated.rs"
    );
}

#[test]
fn policy_enforces_work_budget_with_truncation() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            "pub fn route(input: String) { crate::middle::one(input); }",
        ),
        parsed(
            "/project/src/middle.rs",
            "pub fn one(value: String) { two(value); } fn two(value: String) { three(value); } fn three(value: String) { crate::transport::send(value); }",
        ),
        parsed("/project/src/transport.rs", ACCEPTING_SINK),
    ];
    let mut config = policy(8);
    config.work_budget = 2;
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &config).unwrap();
    assert!(scan.detections.is_empty());
    assert!(
        scan.summary.truncated_paths > 0,
        "exhausted policy work_budget must report truncated_paths"
    );
}
