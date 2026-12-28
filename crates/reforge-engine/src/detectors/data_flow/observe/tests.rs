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
        Path::new(""),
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
        Path::new(""),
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

fn node_at(id: &str, path: &str, function: &str, module: &str) -> FlowLocation {
    FlowLocation {
        id: id.into(),
        kind: FlowNodeKind::Parameter,
        language: "rust".into(),
        path: path.into(),
        line: 1,
        function: function.into(),
        module: module.into(),
        name: id.into(),
    }
}

fn exact_call_edge(
    from: usize,
    to: usize,
    path: &str,
    site: &str,
) -> super::super::model::FlowEdge {
    super::super::model::FlowEdge {
        from,
        to,
        kind: FlowEdgeKind::ArgumentToParameter,
        resolution: FlowResolution::Exact,
        path: path.into(),
        line: 1,
        name: "call".into(),
        call_site: Some(site.into()),
        transition: CallTransition::Enter,
    }
}

#[test]
fn test_file_callers_do_not_poison_production_sources() {
    let mut graph = FlowGraph {
        nodes: vec![
            node_at(
                "test_arg",
                "tests/service_test.rs",
                "test_entry",
                "tests::service_test",
            ),
            node_at("p0", "src/a.rs", "crate::a::entry", "crate::a"),
            node_at("p1", "src/b.rs", "crate::b::step1", "crate::b"),
            node_at("p2", "src/c.rs", "crate::c::step2", "crate::c"),
            node_at("p3", "src/d.rs", "crate::d::step3", "crate::d"),
            node_at("p4", "src/e.rs", "crate::e::sink", "crate::e"),
        ],
        ..FlowGraph::default()
    };
    // Test file calls production entrypoint p0.
    graph.add_edge(exact_call_edge(0, 1, "tests/service_test.rs", "test-site"));
    // Production 4-hop relay chain p0 -> p1 -> p2 -> p3 -> p4.
    graph.add_edge(exact_call_edge(1, 2, "src/a.rs", "s1"));
    graph.add_edge(exact_call_edge(2, 3, "src/b.rs", "s2"));
    graph.add_edge(exact_call_edge(3, 4, "src/c.rs", "s3"));
    graph.add_edge(exact_call_edge(4, 5, "src/d.rs", "s4"));
    graph.finish();

    let result = evaluate(Path::new(""), &graph, &DataFlowConfig::default());
    assert_eq!(
        result.detections.len(),
        1,
        "test-file caller must not disqualify production entrypoint p0 as an observe source"
    );
    assert_eq!(result.detections[0].kind, Rule::ExcessiveRelay);
    assert_eq!(
        result.detections[0]
            .flow_witness
            .as_ref()
            .unwrap()
            .source
            .function,
        "crate::a::entry"
    );
}

#[test]
fn branch_merge_diamond_memoization_avoids_exponential_blowup() {
    // 14 sequential diamonds => 2^14 = 16,384 paths without memoization,
    // followed by a 4-hop relay chain. With memoization and work_budget = 500,
    // search finishes cleanly with 0 truncation and still finds the relay.
    let mut graph = FlowGraph::default();
    let mut prev = 0usize;
    graph.nodes.push(node_at("s0", "src/m0.rs", "m0::f0", "m0"));
    for stage in 0..14 {
        let left = graph.nodes.len();
        graph.nodes.push(FlowLocation {
            kind: FlowNodeKind::Local,
            ..node_at(&format!("l{stage}"), "src/m0.rs", "m0::f0", "m0")
        });
        let right = graph.nodes.len();
        graph.nodes.push(FlowLocation {
            kind: FlowNodeKind::Local,
            ..node_at(&format!("r{stage}"), "src/m0.rs", "m0::f0", "m0")
        });
        let merge = graph.nodes.len();
        graph.nodes.push(FlowLocation {
            kind: FlowNodeKind::Local,
            ..node_at(&format!("m{stage}"), "src/m0.rs", "m0::f0", "m0")
        });
        for (from, to) in [(prev, left), (prev, right), (left, merge), (right, merge)] {
            graph.add_edge(super::super::model::FlowEdge {
                from,
                to,
                kind: FlowEdgeKind::Assignment,
                resolution: FlowResolution::Exact,
                path: "src/m0.rs".into(),
                line: stage + 1,
                name: "branch".into(),
                call_site: None,
                transition: CallTransition::None,
            });
        }
        prev = merge;
    }
    for hop in 1..=4 {
        let next = graph.nodes.len();
        graph.nodes.push(node_at(
            &format!("h{hop}"),
            &format!("src/m{hop}.rs"),
            &format!("m{hop}::f{hop}"),
            &format!("m{hop}"),
        ));
        graph.add_edge(exact_call_edge(
            prev,
            next,
            &format!("src/m{}.rs", hop - 1),
            &format!("call-{hop}"),
        ));
        prev = next;
    }
    graph.finish();

    let result = evaluate(
        Path::new(""),
        &graph,
        &DataFlowConfig {
            max_path_steps: 40,
            work_budget: 500,
            ..DataFlowConfig::default()
        },
    );
    assert_eq!(
        result.truncated_paths, 0,
        "diamond memoization must prevent exponential path blowup"
    );
    assert_eq!(result.detections.len(), 1);
    assert_eq!(result.detections[0].kind, Rule::ExcessiveRelay);
}

#[test]
fn work_budget_slices_fairly_and_records_skipped_sources() {
    // Source 0 fans out into a wide tree that exhausts its slice;
    // Source 1 is a clean 4-hop relay that must NOT be starved by source 0.
    let mut graph = FlowGraph::default();
    let s0 = graph.nodes.len();
    graph
        .nodes
        .push(node_at("wide", "src/w.rs", "w::root", "w"));
    for branch in 0..40 {
        let child = graph.nodes.len();
        graph.nodes.push(FlowLocation {
            kind: FlowNodeKind::Local,
            ..node_at(&format!("w{branch}"), "src/w.rs", "w::root", "w")
        });
        graph.add_edge(super::super::model::FlowEdge {
            from: s0,
            to: child,
            kind: FlowEdgeKind::Assignment,
            resolution: FlowResolution::Exact,
            path: "src/w.rs".into(),
            line: branch + 1,
            name: "wide".into(),
            call_site: None,
            transition: CallTransition::None,
        });
    }
    let mut prev = graph.nodes.len();
    graph.nodes.push(node_at("r0", "src/r0.rs", "r0::f0", "r0"));
    for hop in 1..=4 {
        let next = graph.nodes.len();
        graph.nodes.push(node_at(
            &format!("r{hop}"),
            &format!("src/r{hop}.rs"),
            &format!("r{hop}::f{hop}"),
            &format!("r{hop}"),
        ));
        graph.add_edge(exact_call_edge(
            prev,
            next,
            "src/r0.rs",
            &format!("r-{hop}"),
        ));
        prev = next;
    }
    graph.finish();

    let fair = evaluate(
        Path::new(""),
        &graph,
        &DataFlowConfig {
            work_budget: 20,
            ..DataFlowConfig::default()
        },
    );
    assert_eq!(fair.evaluated_sources, 2, "source 1 must not be starved");
    assert!(
        fair.detections
            .iter()
            .any(|d| d.kind == Rule::ExcessiveRelay),
        "source 1 relay must be detected despite source 0 hitting its slice"
    );
    assert!(fair.truncated_paths > 0);

    // When budget < source count, skipped sources MUST be recorded in truncated_paths.
    let starved = evaluate(
        Path::new(""),
        &graph,
        &DataFlowConfig {
            work_budget: 1,
            ..DataFlowConfig::default()
        },
    );
    assert_eq!(starved.evaluated_sources, 1);
    assert!(
        starved.truncated_paths >= 1,
        "skipped sources must be counted in truncated_paths"
    );
}

#[test]
fn terminal_detection_handles_mismatched_return_edges_and_cycles() {
    // 4-hop chain p0 -> p1 -> p2 -> p3 -> p4 where p4 has ONLY an infeasible
    // ReturnToResult edge for an unrelated call site AND a cycle edge back to p2.
    let mut graph = FlowGraph {
        nodes: vec![
            node_at("p0", "src/m0.rs", "m0::f0", "m0"),
            node_at("p1", "src/m1.rs", "m1::f1", "m1"),
            node_at("p2", "src/m2.rs", "m2::f2", "m2"),
            node_at("p3", "src/m3.rs", "m3::f3", "m3"),
            node_at("p4", "src/m4.rs", "m4::f4", "m4"),
            FlowLocation {
                kind: FlowNodeKind::CallResult,
                ..node_at("other_res", "src/other.rs", "other::caller", "other")
            },
        ],
        ..FlowGraph::default()
    };
    graph.add_edge(exact_call_edge(0, 1, "src/m0.rs", "c1"));
    graph.add_edge(exact_call_edge(1, 2, "src/m1.rs", "c2"));
    graph.add_edge(exact_call_edge(2, 3, "src/m2.rs", "c3"));
    graph.add_edge(exact_call_edge(3, 4, "src/m3.rs", "c4"));
    // Infeasible return edge (mismatched call site)
    graph.add_edge(super::super::model::FlowEdge {
        from: 4,
        to: 5,
        kind: FlowEdgeKind::ReturnToResult,
        resolution: FlowResolution::Exact,
        path: "src/other.rs".into(),
        line: 10,
        name: "mismatched return".into(),
        call_site: Some("unrelated-caller".into()),
        transition: CallTransition::Return,
    });
    // Cycle edge back to p2 (already on path)
    graph.add_edge(super::super::model::FlowEdge {
        from: 4,
        to: 2,
        kind: FlowEdgeKind::Assignment,
        resolution: FlowResolution::Exact,
        path: "src/m4.rs".into(),
        line: 11,
        name: "cycle".into(),
        call_site: None,
        transition: CallTransition::None,
    });
    graph.finish();

    let result = evaluate(Path::new(""), &graph, &DataFlowConfig::default());
    assert_eq!(
        result.detections.len(),
        1,
        "p4 has no feasible outgoing edge and must be recorded as a terminal sink"
    );
    assert_eq!(result.detections[0].kind, Rule::ExcessiveRelay);
    assert_eq!(result.truncated_paths, 0);
}
