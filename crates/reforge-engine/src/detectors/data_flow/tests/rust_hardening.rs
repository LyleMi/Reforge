use super::*;

#[test]
fn rust_if_and_match_expressions_merge_branch_values() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            r#"
pub fn if_expr(first: String, second: String, flag: bool) {
    let value = if flag { first } else { second };
    crate::transport::send(value);
}

pub fn else_if_expr(a: String, b: String, c: String, n: u8) {
    let value = if n == 0 {
        a
    } else if n == 1 {
        b
    } else {
        c
    };
    crate::transport::send(value);
}

pub fn match_expr(input: String, backup: String, code: u8) {
    let value = match code {
        0 => input,
        1 => {
            let alias = backup;
            alias
        }
        _ => String::new(),
    };
    crate::transport::send(value);
}
"#,
        ),
        parsed("/project/src/transport.rs", ACCEPTING_SINK),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(4)).unwrap();
    assert_eq!(scan.summary.unresolved_edges, 0, "{:#?}", scan.summary);
    let mut sources = scan
        .detections
        .iter()
        .filter_map(|d| d.flow_witness.as_ref())
        .map(|w| (w.source.function.as_str(), w.source.name.as_str()))
        .collect::<Vec<_>>();
    sources.sort_unstable();
    assert_eq!(
        sources,
        [
            ("crate::application::else_if_expr", "a"),
            ("crate::application::else_if_expr", "b"),
            ("crate::application::else_if_expr", "c"),
            ("crate::application::if_expr", "first"),
            ("crate::application::if_expr", "second"),
            ("crate::application::match_expr", "backup"),
            ("crate::application::match_expr", "input"),
        ]
    );
}

#[test]
fn rust_unwraps_result_and_option_for_method_dispatch() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            r#"
use crate::transport::{Client, connect, maybe_client};

pub fn via_try(input: String) -> Result<(), String> {
    let client = connect()?;
    client.emit(input);
    Ok(())
}

pub fn via_unwrap(input: String) {
    let client = connect().unwrap();
    client.emit(input);
}

pub fn via_expect(input: String) {
    let client = maybe_client().expect("client");
    client.emit(input);
}

pub fn via_if_let_some(input: String) {
    if let Some(client) = maybe_client() {
        client.emit(input);
    }
}

pub fn via_if_let_ok(input: String) {
    if let Ok(client) = connect() {
        client.emit(input);
    }
}

pub fn via_match_ok(input: String) {
    match connect() {
        Ok(client) => client.emit(input),
        Err(_) => {}
    }
}

pub fn via_chained_try(input: String) -> Result<(), String> {
    connect()?.emit(input);
    Ok(())
}
"#,
        ),
        parsed(
            "/project/src/transport.rs",
            r#"
pub struct Client;

impl Client {
    pub fn emit(&self, value: String) {
        send(value);
    }
}

pub fn connect() -> Result<Client, String> {
    Ok(Client)
}

pub fn maybe_client() -> Option<Client> {
    Some(Client)
}

pub fn send(value: String) {
    let _accepted = value;
}
"#,
        ),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(6)).unwrap();
    assert_eq!(scan.summary.unresolved_edges, 0, "{:#?}", scan.summary);
    let mut fns = scan
        .detections
        .iter()
        .filter_map(|d| d.flow_witness.as_ref())
        .map(|w| w.source.function.as_str())
        .collect::<Vec<_>>();
    fns.sort_unstable();
    assert_eq!(
        fns,
        [
            "crate::application::via_chained_try",
            "crate::application::via_expect",
            "crate::application::via_if_let_ok",
            "crate::application::via_if_let_some",
            "crate::application::via_match_ok",
            "crate::application::via_try",
            "crate::application::via_unwrap",
        ]
    );
}

#[test]
fn rust_resolves_cross_crate_workspace_calls_and_reexports() -> anyhow::Result<()> {
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let root = std::env::temp_dir().join(format!("reforge-flow-xcrate-{suffix}"));
    let app = root.join("crates/app");
    let core_lib = root.join("crates/core-lib");
    std::fs::create_dir_all(app.join("src/application"))?;
    std::fs::create_dir_all(core_lib.join("src"))?;
    std::fs::write(
        app.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
    )?;
    std::fs::write(
        core_lib.join("Cargo.toml"),
        "[package]\nname = \"core-lib\"\nversion = \"0.1.0\"\n",
    )?;

    let files = vec![
        parsed(
            &app.join("src/application/mod.rs").to_string_lossy(),
            r#"
use core_lib::{Client, send_reexport};
use core_lib::transport::send;

pub fn direct_import(input: String) {
    send(input);
}

pub fn via_reexport(input: String) {
    send_reexport(input);
}

pub fn via_client(input: String) {
    let client = Client::new();
    client.emit(input);
}

pub fn cannot_call_private(input: String) {
    core_lib::transport::private_send(input);
}
"#,
        ),
        parsed(
            &core_lib.join("src/lib.rs").to_string_lossy(),
            "pub use crate::transport::{Client, send as send_reexport};\n",
        ),
        parsed(
            &core_lib.join("src/transport.rs").to_string_lossy(),
            r#"
pub struct Client;
impl Client {
    pub fn new() -> Self { Self }
    pub fn emit(&self, value: String) { send(value); }
}
pub fn send(value: String) { let _accepted = value; }
fn private_send(value: String) { send(value); }
"#,
        ),
    ];
    let mut config = policy(6);
    config.boundaries[0].protected_paths = vec!["crates/app/src/application".into()];
    config.boundaries[0].sinks[0].path = "crates/core-lib/src/transport.rs".into();

    let scan = scan_data_flow(&root, &files, &[], &config)?;
    let mut fns = scan
        .detections
        .iter()
        .filter_map(|d| d.flow_witness.as_ref())
        .map(|w| w.source.function.as_str())
        .collect::<Vec<_>>();
    fns.sort_unstable();
    assert_eq!(
        fns,
        [
            "crate::application::direct_import",
            "crate::application::via_client",
            "crate::application::via_reexport",
        ]
    );
    assert_eq!(scan.summary.unresolved_edges, 1);
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn rust_closure_and_combinator_forwarding_reduces_unresolved_noise() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            r#"
pub fn local_closure(input: String) {
    let forward = |v| crate::transport::send(v);
    forward(input);
}

pub fn option_map(input: Option<String>) {
    let _ = input.map(|v| crate::transport::send(v));
}

pub fn iife_and_idioms(input: String) {
    if !input.is_empty() {
        let forwarded = (|v| v)(input);
        crate::transport::send(forwarded);
    }
}

pub fn drop_idiom(input: String) {
    drop(input);
}
"#,
        ),
        parsed("/project/src/transport.rs", ACCEPTING_SINK),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(6)).unwrap();
    assert_eq!(scan.summary.unresolved_edges, 0, "{:#?}", scan.summary);
    let mut fns = scan
        .detections
        .iter()
        .filter_map(|d| d.flow_witness.as_ref())
        .map(|w| w.source.function.as_str())
        .collect::<Vec<_>>();
    fns.sort_unstable();
    assert_eq!(
        fns,
        [
            "crate::application::iife_and_idioms",
            "crate::application::local_closure",
            "crate::application::option_map",
        ]
    );
}

#[test]
fn rust_unresolved_and_arity_mismatch_calls_stay_unlinked_without_false_edges() {
    let files = vec![
        parsed(
            "/project/src/application/mod.rs",
            r#"
pub fn bad_calls(input: String) {
    crate::transport::send(input.clone(), input.clone());
    missing_symbol(input);
}
"#,
        ),
        parsed("/project/src/transport.rs", ACCEPTING_SINK),
    ];
    let scan = scan_data_flow(Path::new(PROJECT_ROOT), &files, &[], &policy(6)).unwrap();
    assert!(scan.detections.is_empty(), "{:#?}", scan.detections);
    assert!(scan.summary.unresolved_edges >= 2, "{:#?}", scan.summary);
}
