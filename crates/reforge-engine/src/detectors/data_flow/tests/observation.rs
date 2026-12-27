use super::*;

#[test]
fn relay_requires_all_inclusive_minimums() {
    let files = vec![
        parsed(
            "/project/src/root.py",
            "def root(x):\n    return first(x)\n",
        ),
        parsed(
            "/project/src/first.py",
            "def first(x):\n    return second(x)\n",
        ),
        parsed(
            "/project/src/second.py",
            "def second(x):\n    return third(x)\n",
        ),
        parsed(
            "/project/src/third.py",
            "def third(x):\n    return fourth(x)\n",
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
            "def root(value):\n    one(value)\n    two(value)\n    three(value)\n    four(value)\n",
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
fn policy_modeled_field_edges_preserve_modeled_resolution() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            r#"
pub struct Envelope { pub body: String }
pub fn route(input: Envelope) {
    let body = input.body;
    crate::transport::send(body);
}
"#,
        ),
        parsed("/project/src/transport.rs", ACCEPTING_SINK),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(4)).unwrap();
    assert_eq!(scan.detections.len(), 1);
    let witness = scan.detections[0].flow_witness.as_ref().unwrap();
    assert_eq!(
        witness.resolution,
        crate::model::FlowResolution::Modeled,
        "witness traversing FieldRead must be Modeled, not Exact"
    );
    assert!(
        witness
            .ordered_steps
            .iter()
            .any(|step| step.resolution == crate::model::FlowResolution::Modeled),
        "modeled edge step must retain Modeled resolution"
    );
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
