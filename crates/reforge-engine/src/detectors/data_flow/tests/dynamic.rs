use super::*;

#[test]
fn dynamic_ast_imports_support_multiline_default_namespace_commonjs_and_python() {
    let js_files = vec![
        parsed(
            "/project/src/application.js",
            r#"
import {
  send,
  send as aliasedSend,
} from './transport.js';
import defaultSend from './default_transport.js';
import * as nsTransport from './transport.js';
const cjsMod = require('./cjs_transport.js');
const { cjsSend } = require('./cjs_transport.js');

export function viaMultiline(x) { send(x); }
export function viaAlias(x) { aliasedSend(x); }
export function viaDefault(x) { defaultSend(x); }
export function viaNamespace(x) { nsTransport.send(x); }
export function viaCjsNs(x) { cjsMod.cjsSend(x); }
export function viaCjsDestructured(x) { cjsSend(x); }
"#,
        ),
        parsed(
            "/project/src/transport.js",
            "export function send(value) { return value; }",
        ),
        parsed(
            "/project/src/default_transport.js",
            "export default function deliver(value) { return value; }",
        ),
        parsed(
            "/project/src/cjs_transport.js",
            "function cjsSend(value) { return value; }\nmodule.exports = { cjsSend };\n",
        ),
    ];
    let js_policy = DataFlowConfig {
        max_function_hops: 4,
        boundaries: vec![DataFlowBoundaryConfig {
            name: "js-imports".into(),
            language: "javascript".into(),
            protected_paths: vec!["src/application.js".into()],
            adapter_paths: vec!["src/adapters".into()],
            sinks: vec![
                DataFlowSinkConfig {
                    path: "src/transport.js".into(),
                    symbol: "javascript:src/transport.js::send".into(),
                },
                DataFlowSinkConfig {
                    path: "src/default_transport.js".into(),
                    symbol: "javascript:src/default_transport.js::deliver".into(),
                },
                DataFlowSinkConfig {
                    path: "src/cjs_transport.js".into(),
                    symbol: "javascript:src/cjs_transport.js::cjsSend".into(),
                },
            ],
            exempt_paths: Vec::new(),
        }],
        ..DataFlowConfig::default()
    };
    let js_scan = scan_data_flow(Path::new(PROJECT_ROOT), &js_files, &[], &js_policy).unwrap();
    assert_eq!(
        js_scan.summary.unresolved_edges, 0,
        "{:#?}",
        js_scan.summary
    );
    let mut js_fns = js_scan
        .detections
        .iter()
        .filter_map(|d| d.flow_witness.as_ref())
        .map(|w| w.source.function.as_str())
        .collect::<Vec<_>>();
    js_fns.sort_unstable();
    assert_eq!(
        js_fns,
        [
            "javascript:src/application.js::viaAlias",
            "javascript:src/application.js::viaCjsDestructured",
            "javascript:src/application.js::viaCjsNs",
            "javascript:src/application.js::viaDefault",
            "javascript:src/application.js::viaMultiline",
            "javascript:src/application.js::viaNamespace",
        ]
    );

    let py_files = vec![
        parsed(
            "/project/src/application.py",
            r#"
import transport
from transport import (
    send,
    send as aliased_send,
)

def via_mod(x):
    transport.send(x)

def via_multiline(x):
    send(x)

def via_alias(x):
    aliased_send(x)
"#,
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
        &dynamic_policy(
            "python",
            "src/transport.py",
            "python:src/transport.py::send",
        ),
    )
    .unwrap();
    assert_eq!(
        py_scan.summary.unresolved_edges, 0,
        "{:#?}",
        py_scan.summary
    );
    assert_eq!(py_scan.detections.len(), 3);
}

#[test]
fn dynamic_indexes_methods_and_resolves_this_self_and_module_calls() {
    let ts_files = vec![
        parsed(
            "/project/src/application.ts",
            r#"
import * as transport from './transport';

export class Handler {
    public route(input: string): void {
        this.forward(input);
    }

    private forward(payload: string): void {
        transport.send(payload);
    }
}
"#,
        ),
        parsed(
            "/project/src/transport.ts",
            "export function send(value: string): string { return value; }",
        ),
    ];
    let ts_scan = scan_data_flow(
        Path::new(PROJECT_ROOT),
        &ts_files,
        &[],
        &dynamic_policy(
            "typescript",
            "src/transport.ts",
            "typescript:src/transport.ts::send",
        ),
    )
    .unwrap();
    assert_eq!(
        ts_scan.summary.unresolved_edges, 0,
        "{:#?}",
        ts_scan.summary
    );
    assert!(
        ts_scan
            .detections
            .iter()
            .any(|d| d.flow_witness.as_ref().unwrap().source.function
                == "typescript:src/application.ts::Handler::route"),
        "expected TS class method bypass via this.forward -> transport.send: {:#?}",
        ts_scan.detections
    );

    let py_files = vec![
        parsed(
            "/project/src/application.py",
            r#"
import transport

class Handler:
    def route(self, payload):
        self.forward(payload)

    def forward(self, value):
        transport.send(value)
"#,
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
        &dynamic_policy(
            "python",
            "src/transport.py",
            "python:src/transport.py::send",
        ),
    )
    .unwrap();
    assert_eq!(
        py_scan.summary.unresolved_edges, 0,
        "{:#?}",
        py_scan.summary
    );
    assert!(
        py_scan
            .detections
            .iter()
            .any(|d| d.flow_witness.as_ref().unwrap().source.function
                == "python:src/application.py::Handler::route"),
        "expected Python class method bypass via self.forward -> transport.send: {:#?}",
        py_scan.detections
    );
}

#[test]
fn dynamic_does_not_link_unimported_functions_across_modules() {
    let js_files = vec![
        parsed(
            "/project/src/application.js",
            "export function route(input) { privateHelper(input); }",
        ),
        parsed(
            "/project/src/unrelated.js",
            "function privateHelper(value) { return value; }",
        ),
    ];
    let js_scan = scan_data_flow_with_ir(
        Path::new(PROJECT_ROOT),
        &js_files,
        &[],
        &observe_config(),
        true,
    )
    .unwrap();
    assert!(js_scan.summary.unresolved_edges > 0);
    assert!(
        js_scan
            .summary
            .program
            .as_ref()
            .unwrap()
            .edges
            .iter()
            .all(|edge| edge.kind != FlowEdgeKind::ArgumentToParameter),
        "must not link unimported private JS function across modules"
    );

    let py_files = vec![
        parsed(
            "/project/src/application.py",
            "def route(input):\n    _private_helper(input)\n",
        ),
        parsed(
            "/project/src/unrelated.py",
            "def _private_helper(value):\n    return value\n",
        ),
    ];
    let py_scan = scan_data_flow_with_ir(
        Path::new(PROJECT_ROOT),
        &py_files,
        &[],
        &observe_config(),
        true,
    )
    .unwrap();
    assert!(py_scan.summary.unresolved_edges > 0);
    assert!(
        py_scan
            .summary
            .program
            .as_ref()
            .unwrap()
            .edges
            .iter()
            .all(|edge| edge.kind != FlowEdgeKind::ArgumentToParameter),
        "must not link unimported private Python function across modules"
    );
}

#[test]
fn dynamic_destructured_and_default_parameters_preserve_arity() {
    let ts_files = vec![
        parsed(
            "/project/src/application.ts",
            r#"
import { send } from './transport';

const DEFAULT_RETRIES = 3;

function unpack({ payload, meta }: { payload: string; meta?: string }, retries: number = DEFAULT_RETRIES) {
    send(payload);
}

export function route(input: string) {
    unpack(input);
}
"#,
        ),
        parsed(
            "/project/src/transport.ts",
            "export function send(value: string) { return value; }",
        ),
    ];
    let ts_scan = scan_data_flow(
        Path::new(PROJECT_ROOT),
        &ts_files,
        &[],
        &dynamic_policy(
            "typescript",
            "src/transport.ts",
            "typescript:src/transport.ts::send",
        ),
    )
    .unwrap();
    assert_eq!(
        ts_scan.summary.unresolved_edges, 0,
        "{:#?}",
        ts_scan.summary
    );
    assert!(
        ts_scan
            .detections
            .iter()
            .any(|d| d.flow_witness.as_ref().unwrap().source.function
                == "typescript:src/application.ts::route"),
        "destructured + default TS params must not fail arity check"
    );

    let js_files = vec![
        parsed(
            "/project/src/application.js",
            r#"
import { send } from './transport.js';

const DEFAULT_OPT = 1;
function relay({ a, b }, opt = DEFAULT_OPT) {
    send(b);
}
export function route(input) {
    relay(input);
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
    assert_eq!(
        js_scan.summary.unresolved_edges, 0,
        "{:#?}",
        js_scan.summary
    );
    assert!(
        js_scan
            .detections
            .iter()
            .any(|d| d.flow_witness.as_ref().unwrap().source.function
                == "javascript:src/application.js::route")
    );

    let py_files = vec![
        parsed(
            "/project/src/application.py",
            r#"
from transport import send

DEFAULT_TIMEOUT = 10

def helper(value: str, timeout: int = DEFAULT_TIMEOUT):
    send(value)

def route(input: str):
    helper(input)
"#,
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
        &dynamic_policy(
            "python",
            "src/transport.py",
            "python:src/transport.py::send",
        ),
    )
    .unwrap();
    assert_eq!(
        py_scan.summary.unresolved_edges, 0,
        "{:#?}",
        py_scan.summary
    );
    assert!(
        py_scan
            .detections
            .iter()
            .any(|d| d.flow_witness.as_ref().unwrap().source.function
                == "python:src/application.py::route")
    );
}

#[test]
fn dynamic_await_and_ts_type_assertions_preserve_relay_ratio() {
    let ts_files = vec![
        parsed(
            "/project/src/a.ts",
            "import { b } from './b';\nexport async function a(x: unknown) { return await b(x as string); }",
        ),
        parsed(
            "/project/src/b.ts",
            "import { c } from './c';\nexport async function b(x: string | undefined) { return await c(x!); }",
        ),
        parsed(
            "/project/src/c.ts",
            "import { d } from './d';\nexport async function c(x: string) { return await d(x as string); }",
        ),
        parsed(
            "/project/src/d.ts",
            "import { e } from './e';\nexport async function d(x: string) { return await e(x!); }",
        ),
        parsed(
            "/project/src/e.ts",
            "export async function e(x: string) { const consumed = x; }",
        ),
    ];
    let ts_scan = scan_data_flow_with_ir(
        Path::new(PROJECT_ROOT),
        &ts_files,
        &[],
        &observe_config(),
        true,
    )
    .unwrap();
    let program = ts_scan.summary.program.as_ref().unwrap();
    assert!(
        program
            .edges
            .iter()
            .all(|edge| edge.kind != FlowEdgeKind::Transformation),
        "await, `as T`, and `!` must not emit Transformation edges: {:#?}",
        program.edges
    );
    let relay = ts_scan
        .detections
        .iter()
        .find(|d| d.kind == Rule::ExcessiveRelay)
        .expect("4-hop async TS relay with await/as/! must still trigger ExcessiveRelay");
    assert!(
        relay
            .metrics
            .iter()
            .any(|m| { m.name == crate::model::MetricId::FlowRelayRatioPercent && m.value == 100 })
    );

    let py_files = vec![
        parsed(
            "/project/src/a.py",
            "from b import b\nasync def a(x):\n    return await b(x)\n",
        ),
        parsed(
            "/project/src/b.py",
            "from c import c\nasync def b(x):\n    return await c(x)\n",
        ),
        parsed(
            "/project/src/c.py",
            "from d import d\nasync def c(x):\n    return await d(x)\n",
        ),
        parsed(
            "/project/src/d.py",
            "from e import e\nasync def d(x):\n    return await e(x)\n",
        ),
        parsed("/project/src/e.py", "async def e(x):\n    consumed = x\n"),
    ];
    let py_scan = scan_data_flow_with_ir(
        Path::new(PROJECT_ROOT),
        &py_files,
        &[],
        &observe_config(),
        true,
    )
    .unwrap();
    assert!(
        py_scan
            .summary
            .program
            .as_ref()
            .unwrap()
            .edges
            .iter()
            .all(|edge| edge.kind != FlowEdgeKind::Transformation),
        "Python await must not emit Transformation edges"
    );
    assert!(
        py_scan
            .detections
            .iter()
            .any(|d| d.kind == Rule::ExcessiveRelay),
        "4-hop async Python relay with await must trigger ExcessiveRelay"
    );
}
