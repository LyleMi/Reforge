use super::*;
use crate::model::{FlowLocation, FlowNodeKind};

fn node(id: &str, function: &str) -> FlowLocation {
    FlowLocation {
        id: id.into(),
        kind: FlowNodeKind::Parameter,
        language: "rust".into(),
        path: "src/lib.rs".into(),
        line: 1,
        function: function.into(),
        module: function.into(),
        name: id.into(),
    }
}

#[test]
fn truncated_source_does_not_emit_exact_detection() {
    let mut graph = FlowGraph {
        nodes: vec![node("a", "a"), node("b", "b"), node("c", "c")],
        ..FlowGraph::default()
    };
    for (from, to) in [(0, 1), (1, 2)] {
        graph.add_edge(super::super::model::FlowEdge {
            from,
            to,
            kind: FlowEdgeKind::Assignment,
            resolution: FlowResolution::Exact,
            path: "src/lib.rs".into(),
            line: 1,
            name: "relay".into(),
            call_site: None,
            transition: CallTransition::None,
        });
    }
    graph.finish();
    let result = evaluate(
        &graph,
        &DataFlowConfig {
            max_path_steps: 1,
            ..DataFlowConfig::default()
        },
    );
    assert!(result.detections.is_empty());
    assert!(result.truncated_paths > 0);
}

#[test]
fn keeps_valid_completed_detection_when_sibling_branch_truncates() {
    // Source 0 -> 1 -> 2 -> 3 -> 4 (4 function hops, >= 2 modules, completes in 4 steps)
    // Sibling branch: 0 -> 5 -> 6 -> 7 -> 8 -> 9 -> 10 (exceeds max_path_steps = 4 and truncates)
    let mut graph = FlowGraph {
        nodes: vec![
            node("s0", "m0::f0"),
            node("s1", "m1::f1"),
            node("s2", "m2::f2"),
            node("s3", "m3::f3"),
            node("s4", "m4::f4"),
            node("t1", "m5::t1"),
            node("t2", "m5::t2"),
            node("t3", "m5::t3"),
            node("t4", "m5::t4"),
            node("t5", "m5::t5"),
        ],
        ..FlowGraph::default()
    };
    for (from, to) in [(0, 1), (1, 2), (2, 3), (3, 4)] {
        graph.add_edge(super::super::model::FlowEdge {
            from,
            to,
            kind: FlowEdgeKind::ArgumentToParameter,
            resolution: FlowResolution::Exact,
            path: "src/lib.rs".into(),
            line: 1,
            name: "call".into(),
            call_site: Some(format!("site-{from}-{to}")),
            transition: CallTransition::Enter,
        });
    }
    for (from, to) in [(0, 5), (5, 6), (6, 7), (7, 8), (8, 9)] {
        graph.add_edge(super::super::model::FlowEdge {
            from,
            to,
            kind: FlowEdgeKind::Assignment,
            resolution: FlowResolution::Exact,
            path: "src/lib.rs".into(),
            line: 2,
            name: "step".into(),
            call_site: None,
            transition: CallTransition::None,
        });
    }
    graph.finish();
    let result = evaluate(
        &graph,
        &DataFlowConfig {
            max_path_steps: 4,
            max_function_hops: 6,
            max_module_hops: 6,
            ..DataFlowConfig::default()
        },
    );
    assert!(
        result.truncated_paths > 0,
        "long sibling branch must record truncation"
    );
    assert_eq!(
        result.detections.len(),
        1,
        "valid completed relay detection must not be discarded due to sibling truncation"
    );
    let witness = result.detections[0].flow_witness.as_ref().unwrap();
    assert!(witness.truncated);
    assert!(!witness.limitations.is_empty());
}
