use super::*;

#[test]
fn formatting_and_comments_preserve_witness_identity() {
    let transport = parsed(
        "/project/src/transport.rs",
        "pub fn send(value: String) { let _accepted = value; }",
    );
    let first = scan_data_flow(
        Path::new(PROJECT_ROOT),
        &[
            parsed(
                "/project/src/application/mod.rs",
                "pub fn route(input: String) { crate::transport::send(input); }",
            ),
            transport.clone(),
        ],
        &[],
        &policy(4),
    )
    .unwrap();
    let second = scan_data_flow(
        Path::new(PROJECT_ROOT),
        &[
            parsed(
                "/project/src/application/mod.rs",
                "pub fn route(input: String) {\n  // routing\n  crate::transport::send(input);\n}",
            ),
            transport,
        ],
        &[],
        &policy(4),
    )
    .unwrap();
    assert_eq!(
        first.detections[0].semantic_anchor,
        second.detections[0].semantic_anchor
    );

    let wrapped = scan_data_flow(
        Path::new(PROJECT_ROOT),
        &[
            parsed(
                "/project/src/application/mod.rs",
                "pub fn route(input: String) { crate::wrapper::forward(input); }",
            ),
            parsed(
                "/project/src/wrapper.rs",
                "pub fn forward(value: String) { crate::transport::send(value); }",
            ),
            parsed(
                "/project/src/unrelated.rs",
                "pub fn untouched() -> usize { 1 }",
            ),
            parsed(
                "/project/src/transport.rs",
                "pub fn send(value: String) { let _accepted = value; }",
            ),
        ],
        &[],
        &policy(4),
    )
    .unwrap();
    assert_eq!(
        first.detections[0].semantic_anchor,
        wrapped.detections[0].semantic_anchor
    );
    assert_ne!(
        first.detections[0]
            .flow_witness
            .as_ref()
            .unwrap()
            .path_steps,
        wrapped.detections[0]
            .flow_witness
            .as_ref()
            .unwrap()
            .path_steps
    );

    assert_identity_survives_checkout_move(&first.detections[0].semantic_anchor);
}

fn assert_identity_survives_checkout_move(expected: &str) {
    let moved_root = scan_data_flow(
        Path::new("/other-checkout"),
        &[
            parsed(
                "/other-checkout/src/application/mod.rs",
                "pub fn route(input: String) { crate::transport::send(input); }",
            ),
            parsed(
                "/other-checkout/src/transport.rs",
                "pub fn send(value: String) { let _accepted = value; }",
            ),
        ],
        &[],
        &policy(4),
    )
    .unwrap();
    assert_eq!(expected, moved_root.detections[0].semantic_anchor);
}

#[test]
fn dynamic_functions_in_one_file_have_unique_node_ids_and_byte_zero_analysis() {
    let cases = [
        (
            "/project/src/app.py",
            "def first(x):\n    y = x\n    return y\ndef second(a):\n    b = a\n    return b\n",
        ),
        (
            "/project/src/app.js",
            "function first(x) { const y = x; return y; }\nfunction second(a) { const b = a; return b; }\n",
        ),
        (
            "/project/src/app.ts",
            "function first(x: string) { const y = x; return y; }\nfunction second(a: string) { const b = a; return b; }\n",
        ),
    ];
    for (path, source) in cases {
        let scan = scan_data_flow_with_ir(
            Path::new(PROJECT_ROOT),
            &[parsed(path, source)],
            &[],
            &observe_config(),
            true,
        )
        .unwrap();
        let program = scan.summary.program.as_ref().unwrap();
        let mut ids = std::collections::BTreeSet::new();
        for node in &program.nodes {
            assert!(
                ids.insert(node.id.as_str()),
                "duplicate FlowLocation.id {:?} in {path}",
                node.id
            );
        }
        assert!(
            program
                .edges
                .iter()
                .any(|edge| edge.symbol.ends_with("::first")),
            "function starting at byte 0 in {path} must be analyzed, not skipped as file root"
        );
        assert!(
            program
                .edges
                .iter()
                .any(|edge| edge.symbol.ends_with("::second")),
            "second function in {path} must produce distinct edges"
        );
    }
}
