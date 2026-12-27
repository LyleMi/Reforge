use super::*;

#[test]
fn resolves_imports_reexports_self_and_super_paths() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            "use crate::api::send; pub fn imported(input: String) { send(input); } pub fn local(input: String) { self::helper(input); } fn helper(value: String) { super::transport::send(value); }",
        ),
        parsed("/project/src/api.rs", "pub use crate::transport::send;"),
        parsed(
            "/project/src/transport.rs",
            "pub fn send(value: String) { let _accepted = value; }",
        ),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(4)).unwrap();
    let mut source_functions = scan
        .detections
        .iter()
        .filter_map(|detection| detection.flow_witness.as_ref())
        .map(|witness| witness.source.function.as_str())
        .collect::<Vec<_>>();
    source_functions.sort_unstable();
    assert_eq!(
        source_functions,
        [
            "crate::application::helper",
            "crate::application::imported",
            "crate::application::local",
        ]
    );
    assert!(scan.detections.iter().all(|detection| {
        detection
            .flow_witness
            .as_ref()
            .is_some_and(|witness| witness.call_edges <= 2)
    }));
}

#[test]
fn stops_exact_flow_at_transforms_methods_and_macros() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            "pub fn transformed(input: String) { crate::transport::send(normalize(input)); } pub fn method(input: String) { crate::transport::send(input.trim().to_string()); } pub fn macro_value(input: String) { crate::transport::send(format!(\"{input}\")); }",
        ),
        parsed(
            "/project/src/transport.rs",
            "pub fn send(value: String) { let _accepted = value; }",
        ),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(4)).unwrap();
    assert!(scan.detections.is_empty());
    assert!(scan.summary.unresolved_edges >= 3);
}

#[test]
fn tuple_destructuring_shadowing_and_references_keep_exact_aliases() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            "pub fn route(first: String, second: String) { let (chosen, _other) = (first, second); { let chosen = &chosen; crate::transport::send(chosen); } }",
        ),
        parsed(
            "/project/src/transport.rs",
            "pub fn send(value: &String) { let _accepted = value; }",
        ),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(4)).unwrap();
    assert_eq!(scan.detections.len(), 1);
    assert_eq!(
        scan.detections[0]
            .flow_witness
            .as_ref()
            .unwrap()
            .source
            .name,
        "first"
    );
}

#[test]
fn ambiguous_targets_are_coverage_only() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            "pub fn route(input: String) { crate::transport::send(input); }",
        ),
        parsed(
            "/project/src/transport.rs",
            "pub fn send(value: String) { let _accepted = value; }",
        ),
        parsed(
            "/project/src/transport.rs",
            "pub fn send(value: String) { drop(value); }",
        ),
    ];
    let error = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(4)).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("matched 2 public source symbols")
    );
}

#[test]
fn destructured_parameters_and_control_merges_are_coverage_only() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            "pub fn destructured(input: String) { crate::transport::pair((input, String::new())); } pub fn branch(input: String, flag: bool) { let value = if flag { input } else { String::new() }; crate::transport::send(value); }",
        ),
        parsed(
            "/project/src/transport.rs",
            "pub fn pair((first, second): (String, String)) { let _accepted = (first, second); } pub fn send(value: String) { let _accepted = value; }",
        ),
    ];
    let mut config = policy(4);
    config.boundaries[0].sinks.push(DataFlowSinkConfig {
        path: "src/transport.rs".into(),
        symbol: "crate::transport::pair".into(),
    });
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &config).unwrap();
    assert!(scan.detections.is_empty());
    assert!(scan.summary.unresolved_edges >= 2);
}

#[test]
fn rust_if_and_match_reassignments_propagate_forward() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            r#"
pub fn via_if(input: String, flag: bool) {
    let mut value = String::new();
    if flag {
        value = input;
    }
    crate::transport::send(value);
}

pub fn via_if_else(first: String, second: String, flag: bool) {
    let mut value = String::new();
    if flag {
        value = first;
    } else {
        value = second;
    }
    crate::transport::send(value);
}

pub fn via_match(input: String, code: u8) {
    let mut value = String::new();
    match code {
        0 => value = input,
        _ => {}
    }
    crate::transport::send(value);
}
"#,
        ),
        parsed("/project/src/transport.rs", ACCEPTING_SINK),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(4)).unwrap();
    let mut sources = scan
        .detections
        .iter()
        .filter_map(|detection| detection.flow_witness.as_ref())
        .map(|witness| (witness.source.function.as_str(), witness.source.name.as_str()))
        .collect::<Vec<_>>();
    sources.sort_unstable();
    assert_eq!(
        sources,
        [
            ("crate::application::via_if", "input"),
            ("crate::application::via_if_else", "first"),
            ("crate::application::via_if_else", "second"),
            ("crate::application::via_match", "input"),
        ]
    );
}

#[test]
fn rust_impl_methods_pub_crate_and_grouped_use_resolve() {
    let files = vec![
        parsed(
            "/project/src/api.rs",
            "pub(crate) use crate::transport::{send, Client};",
        ),
        parsed(
            "/project/src/application/mod.rs",
            r#"
use crate::api::{send, Client};

pub struct Service;

impl Service {
    pub fn dispatch(&self, input: String) {
        self.forward(input);
    }

    fn forward(&self, payload: String) {
        Self::deliver(payload);
    }

    fn deliver(payload: String) {
        let client = Client::new();
        client.emit(payload);
    }
}

pub fn direct_grouped(input: String) {
    send(input);
}
"#,
        ),
        parsed(
            "/project/src/transport.rs",
            r#"
pub struct Client;

impl Client {
    pub fn new() -> Self {
        Self
    }

    pub fn emit(&self, value: String) {
        send(value);
    }
}

pub fn send(value: String) {
    let _accepted = value;
}
"#,
        ),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(8)).unwrap();
    assert_eq!(scan.summary.unresolved_edges, 0, "{:#?}", scan.summary);
    let mut sources = scan
        .detections
        .iter()
        .filter_map(|detection| detection.flow_witness.as_ref())
        .map(|witness| witness.source.function.as_str())
        .collect::<Vec<_>>();
    sources.sort_unstable();
    assert!(
        sources.contains(&"crate::application::Service::dispatch"),
        "expected inherent impl method bypass, got {sources:?}"
    );
    assert!(
        sources.contains(&"crate::application::direct_grouped"),
        "expected grouped pub(crate) use bypass, got {sources:?}"
    );
}

#[test]
fn rust_transformations_and_constructions_reduce_relay_ratio() {
    let files = vec![
        parsed(
            "/project/src/a.rs",
            "pub fn a(x: usize) -> usize { crate::b::b(x) }",
        ),
        parsed(
            "/project/src/b.rs",
            "pub struct Wrap { pub value: usize } pub fn b(x: usize) -> usize { let w = Wrap { value: x + 1 }; crate::c::c(w.value) }",
        ),
        parsed(
            "/project/src/c.rs",
            "pub fn c(x: usize) -> usize { crate::d::d(x) }",
        ),
        parsed(
            "/project/src/d.rs",
            "pub fn d(x: usize) -> usize { crate::e::e(x) }",
        ),
        parsed("/project/src/e.rs", "pub fn e(x: usize) -> usize { x }"),
    ];
    let scan =
        scan_data_flow_with_ir(Path::new(PROJECT_ROOT), &files, &[], &observe_config(), true)
            .unwrap();
    let program = scan.summary.program.as_ref().unwrap();
    assert!(
        program
            .edges
            .iter()
            .any(|edge| edge.kind == FlowEdgeKind::Transformation),
        "expected binary op Transformation edge in Rust IR"
    );
    assert!(
        program
            .edges
            .iter()
            .any(|edge| edge.kind == FlowEdgeKind::Construction),
        "expected struct literal Construction edge in Rust IR"
    );

    let transformed_chain = vec![
        parsed(
            "/project/src/a.rs",
            "pub fn a(x: usize) -> usize { crate::b::b(x + 1) }",
        ),
        parsed(
            "/project/src/b.rs",
            "pub fn b(x: usize) -> usize { crate::c::c(x) }",
        ),
        parsed(
            "/project/src/c.rs",
            "pub fn c(x: usize) -> usize { crate::d::d(x) }",
        ),
        parsed(
            "/project/src/d.rs",
            "pub fn d(x: usize) -> usize { crate::e::e(x) }",
        ),
        parsed("/project/src/e.rs", "pub fn e(x: usize) -> usize { x }"),
    ];
    let relay_scan =
        scan_data_flow(Path::new(PROJECT_ROOT), &transformed_chain, &[], &observe_config())
            .unwrap();
    assert!(
        relay_scan
            .detections
            .iter()
            .all(|detection| detection.kind != Rule::ExcessiveRelay),
        "transformed 4-hop Rust chain should have relay_ratio_percent = 75% (< 90%): {relay_scan:#?}"
    );
}

#[test]
fn python_multi_dot_relative_imports_resolve_parent_modules() {
    let files = vec![
        parsed(
            "/project/src/pkg/sub/application.py",
            "from ..utils import relay\nfrom ...shared.transport import send\ndef route(input):\n    out = relay(input)\n    send(out)\n",
        ),
        parsed(
            "/project/src/pkg/utils.py",
            "def relay(value):\n    return value\n",
        ),
        parsed(
            "/project/src/other/utils.py",
            "def relay(value):\n    return value\n",
        ),
        parsed(
            "/project/src/shared/transport.py",
            "def send(value):\n    return value\n",
        ),
    ];
    let mut config = dynamic_policy(
        "python",
        "src/shared/transport.py",
        "python:src/shared/transport.py::send",
    );
    config.boundaries[0].protected_paths = vec!["src/pkg/sub/**".into()];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &config).unwrap();
    assert_eq!(scan.summary.unresolved_edges, 0, "{:#?}", scan.summary);
    assert_eq!(scan.detections.len(), 1);
    assert_eq!(scan.detections[0].kind, Rule::AdapterFlowBypass);
}

#[test]
fn javascript_parent_relative_imports_normalize_dot_dot() {
    let files = vec![
        parsed(
            "/project/src/application/handler.js",
            "import { send } from '../transport.js';\nexport function route(input) { send(input); }\n",
        ),
        parsed(
            "/project/src/transport.js",
            "export function send(value) { return value; }\n",
        ),
        parsed(
            "/project/src/other/transport.js",
            "export function send(value) { return value; }\n",
        ),
    ];
    let mut config = dynamic_policy(
        "javascript",
        "src/transport.js",
        "javascript:src/transport.js::send",
    );
    config.boundaries[0].protected_paths = vec!["src/application/**".into()];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &config).unwrap();
    assert_eq!(scan.summary.unresolved_edges, 0, "{:#?}", scan.summary);
    assert_eq!(scan.detections.len(), 1);
    assert_eq!(scan.detections[0].kind, Rule::AdapterFlowBypass);
}

#[test]
fn dynamic_block_scoping_and_branch_merging_preserve_both_paths() {
    let js_files = vec![
        parsed(
            "/project/src/application.js",
            r#"import { send } from './transport.js';
export function branch(first, second, cond) {
  let out = '';
  if (cond) {
    out = first;
  } else {
    out = second;
  }
  send(out);
}
export function shadowed(safe, secret, cond) {
  let out = safe;
  if (cond) {
    let out = secret;
  }
  send(out);
}
"#,
        ),
        parsed(
            "/project/src/transport.js",
            "export function send(value) { return value; }",
        ),
    ];
    let js_scan = scan_data_flow(
        Path::new(PROJECT_ROOT),
        &js_files,
        &[],
        &dynamic_policy(
            "javascript",
            "src/transport.js",
            "javascript:src/transport.js::send",
        ),
    )
    .unwrap();
    let mut js_sources = js_scan
        .detections
        .iter()
        .filter_map(|d| d.flow_witness.as_ref())
        .map(|w| (w.source.function.as_str(), w.source.name.as_str()))
        .collect::<Vec<_>>();
    js_sources.sort_unstable();
    assert_eq!(
        js_sources,
        [
            ("javascript:src/application.js::branch", "first"),
            ("javascript:src/application.js::branch", "second"),
            ("javascript:src/application.js::shadowed", "safe"),
        ]
    );

    let py_files = vec![
        parsed(
            "/project/src/application.py",
            "from transport import send\ndef branch(first, second, cond):\n    if cond:\n        out = first\n    else:\n        out = second\n    send(out)\n",
        ),
        parsed(
            "/project/src/transport.py",
            "def send(value):\n    return value\n",
        ),
    ];
    let py_scan = scan_data_flow(
        Path::new(PROJECT_ROOT),
        &py_files,
        &[],
        &dynamic_policy("python", "src/transport.py", "python:src/transport.py::send"),
    )
    .unwrap();
    let mut py_sources = py_scan
        .detections
        .iter()
        .filter_map(|d| d.flow_witness.as_ref())
        .map(|w| w.source.name.as_str())
        .collect::<Vec<_>>();
    py_sources.sort_unstable();
    assert_eq!(py_sources, ["first", "second"]);
}

#[test]
fn rust_self_shadowing_module_import_terminates_without_infinite_expansion() {
    let files = vec![
        parsed(
            "/project/src/scan/mod.rs",
            "mod coverage;\nuse coverage::coverage;\npub fn run(x: String) -> String { coverage(x) }\n",
        ),
        parsed(
            "/project/src/scan/coverage.rs",
            "pub fn coverage(x: String) -> String { x }\n",
        ),
    ];
    let scan =
        scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &observe_config()).unwrap();
    assert_eq!(scan.summary.unresolved_edges, 0);

    // Also ensure an unresolved call with a self-shadowing `use foo::foo` terminates.
    let unresolved_files = vec![parsed(
        "/project/src/scan/mod.rs",
        "use coverage::coverage;\npub fn run(x: String) -> String { coverage(x) }\n",
    )];
    let unresolved_scan = scan_data_flow(
        Path::new(PROJECT_ROOT),
        &unresolved_files,
        &[],
        &observe_config(),
    )
    .unwrap();
    assert!(unresolved_scan.summary.unresolved_edges > 0);
}

#[test]
fn rust_cfg_test_functions_and_modules_are_excluded_from_dataflow() {
    let files = vec![parsed(
        "/project/src/lib.rs",
        "#[cfg(test)]\npub fn test_helper(x: String) -> String { x }\n#[cfg(test)]\nmod tests {\n    pub fn inside_test_mod(y: String) -> String { y }\n}\npub fn prod_fn(z: String) -> String { z }\n",
    )];
    let scan =
        scan_data_flow_with_ir(Path::new(PROJECT_ROOT), &files, &[], &observe_config(), true)
            .unwrap();
    let program = scan.summary.program.as_ref().unwrap();
    assert!(
        program.nodes.iter().any(|n| n.function == "crate::prod_fn"),
        "production function must remain in graph"
    );
    assert!(
        program
            .nodes
            .iter()
            .all(|n| !n.function.contains("test_helper") && !n.function.contains("inside_test_mod")),
        "cfg(test) functions and modules must be excluded: {:#?}",
        program.nodes
    );
}
