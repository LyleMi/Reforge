use super::*;

fn options() -> StructureOptions {
    StructureOptions {
        max_function_lines: usize::MAX,
        max_function_complexity: usize::MAX,
        max_nesting_depth: usize::MAX,
        max_function_parameters: usize::MAX,
        max_type_lines: usize::MAX,
        max_type_members: usize::MAX,
        max_imports: usize::MAX,
        max_public_items: usize::MAX,
        max_functions_per_file: usize::MAX,
        max_functions_per_100_lines: usize::MAX,
        max_small_function_ratio: usize::MAX,
        min_module_functions: usize::MAX,
        min_clustered_function_percent: 100,
        min_repeated_literal_occurrences: 2,
        min_data_clump_occurrences: usize::MAX,
        max_dir_files: usize::MAX,
        include_test_structure: false,
    }
}

#[test]
fn ignores_rust_serde_attribute_metadata_literals() -> Result<()> {
    let source = r#"
#[derive(serde::Serialize)]
struct Packet {
    #[serde(skip_serializing_if = "Option::is_none")]
    first: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    second: Option<String>,
}
"#;

    let detections = scan_structure(&[SourceFile::new("src/packet.rs", source)], &options())?;

    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::RepeatedLiteral),
        "{detections:#?}"
    );
    Ok(())
}

#[test]
fn detects_repeated_literals_in_rust_function_bodies() -> Result<()> {
    let source = r#"
fn first() -> &'static str { "shared protocol value" }
fn second() -> &'static str { "shared protocol value" }
"#;

    let detections = scan_structure(&[SourceFile::new("src/packet.rs", source)], &options())?;

    assert!(
        detections
            .iter()
            .any(|detection| detection.kind == Rule::RepeatedLiteral),
        "{detections:#?}"
    );
    Ok(())
}

#[test]
fn collects_bash_function_metrics() -> Result<()> {
    let source = r#"
deploy_app() {
  for target in "$@"; do
    if [ -n "$target" ]; then
      case "$target" in
        prod) echo "deploy prod" ;;
        *) echo "deploy other" ;;
      esac
    fi
  done
}
"#;
    let parsed = parse_source_files(&[SourceFile::new("scripts/deploy.sh", source)])?;
    let metrics = collect_raw_structure_metrics(&parsed);

    assert_eq!(metrics.len(), 1);
    let function = &metrics[0].functions[0];
    assert_eq!(function.name, "deploy_app");
    assert_eq!(function.parameter_count, 0);
    assert!(function.complexity >= 5, "{function:?}");
    assert!(function.nesting_depth >= 3, "{function:?}");
    Ok(())
}

#[test]
fn collects_powershell_signature_and_param_block_metrics() -> Result<()> {
    let source = r#"
function Invoke-Deploy($Path, [switch]$Force) {
  if ($Force) {
    foreach ($item in Get-ChildItem $Path) {
      Write-Output $item
    }
  }
}

function Test-Release {
  param([string]$Name, $Count = $DefaultCount)
  while ($Count -gt 0) {
    $Count--
  }
}
"#;
    let parsed = parse_source_files(&[SourceFile::new("scripts/deploy.ps1", source)])?;
    let metrics = collect_raw_structure_metrics(&parsed);
    let functions = &metrics[0].functions;

    assert_eq!(functions.len(), 2, "{functions:?}");
    assert_eq!(functions[0].name, "Invoke-Deploy");
    assert_eq!(functions[0].parameter_count, 2);
    assert!(functions[0].complexity >= 3, "{:?}", functions[0]);
    assert!(functions[0].nesting_depth >= 2, "{:?}", functions[0]);
    assert_eq!(functions[1].name, "Test-Release");
    assert_eq!(functions[1].parameter_count, 2);
    Ok(())
}

#[test]
fn complexity_checks_direct_operator_and_nesting_avoids_double_counting() -> Result<()> {
    let js_source = r#"
function check(a, b, c, d) {
  const x = (a + b) + (c && d);
  const label = a === "foo && bar";
  try {
    doWork(x, label);
  } catch (err) {
    recover(err);
  }
  switch (a) {
    case 1:
      return 1;
    case 2:
      return 2;
  }
  return 0;
}
"#;
    let py_source = r#"
def classify(x):
    if x == 1:
        return "one"
    elif x == 2:
        return "two"
    elif x == 3:
        return "three"
    return "other"
"#;
    let parsed = parse_source_files(&[
        SourceFile::new("src/check.js", js_source),
        SourceFile::new("src/classify.py", py_source),
    ])?;
    let metrics = collect_raw_structure_metrics(&parsed);

    let js_fn = &metrics[0].functions[0];
    assert_eq!(js_fn.complexity, 6, "{js_fn:?}");
    assert_eq!(js_fn.nesting_depth, 1, "{js_fn:?}");

    let py_fn = &metrics[1].functions[0];
    assert_eq!(
        py_fn.nesting_depth, 1,
        "if/elif chain should have depth 1: {py_fn:?}"
    );
    assert_eq!(py_fn.complexity, 4, "base + if + 2 elifs: {py_fn:?}");
    Ok(())
}

#[test]
fn type_metrics_imports_and_public_items_are_accurate_across_languages() -> Result<()> {
    let py_source = r#"
class Service:
    shared = 1
    def run(self):
        local_a = 1
        local_b = 2
        local_c = 3
        return local_a + local_b + local_c
"#;
    let rs_source = r#"
pub struct PublicStruct {
    pub field: i32,
}
pub(crate) struct InternalStruct;
pub(super) fn helper() {}
pub fn exported() {}
impl PublicStruct {
    pub fn first(&self) {}
    fn second(&self) {
        const LOCAL: usize = 1;
        let _ = LOCAL;
    }
}
"#;
    let js_source = r#"
const fs = require("fs");
const path = require("path");
import util from "./util";
function lazy() { return require("dynamic"); }
"#;
    let rb_source = r#"
require "json"
require_relative "helper"
class Worker
  def run; end
end
"#;
    let java_source = r#"
public class OrderService {
    public int timeout;
    public void createOrder() {}
    public void cancelOrder() {}
    private void internalHelper() {}
}
"#;

    let parsed = parse_source_files(&[
        SourceFile::new("src/service.py", py_source),
        SourceFile::new("src/lib.rs", rs_source),
        SourceFile::new("src/app.js", js_source),
        SourceFile::new("src/worker.rb", rb_source),
        SourceFile::new("src/OrderService.java", java_source),
    ])?;
    let metrics = collect_raw_structure_metrics(&parsed);

    assert_eq!(metrics[0].types.len(), 1);
    assert_eq!(metrics[0].types[0].name, "Service");
    assert_eq!(
        metrics[0].types[0].member_count, 2,
        "{:?}",
        metrics[0].types[0]
    );

    let impl_metric = metrics[1]
        .types
        .iter()
        .find(|t| t.name == "PublicStruct" && t.member_count == 2);
    assert!(
        impl_metric.is_some(),
        "expected impl_item TypeMetric for PublicStruct: {:?}",
        metrics[1].types
    );
    assert_eq!(metrics[1].public_items, 2, "{:?}", metrics[1]);
    assert_eq!(metrics[2].imports, 3, "{:?}", metrics[2]);
    assert_eq!(metrics[3].imports, 2, "{:?}", metrics[3]);
    assert_eq!(metrics[4].public_items, 4, "{:?}", metrics[4]);
    Ok(())
}

#[test]
fn repeated_literal_filters_structural_tags_and_match_arms_without_hardcoded_allowlist()
-> Result<()> {
    let source = r#"
fn inspect(kind: &str) -> &'static str {
    match kind {
        "custom_ast_node" => "custom_ast_node",
        _ => "other_ast_node",
    }
}
fn repeat_tags() -> (&'static str, &'static str, usize, usize) {
    ("custom_ast_node", "custom_ast_node", 0usize, 0usize)
}
"#;
    let detections = scan_structure(&[SourceFile::new("src/ast.rs", source)], &options())?;
    assert!(
        detections.iter().all(|d| d.kind != Rule::RepeatedLiteral),
        "plain snake_case structural tags, match arms, and small typed integers must not fire RepeatedLiteral: {detections:#?}"
    );
    Ok(())
}

#[test]
fn repeated_literal_ignores_shell_variable_expansions_but_keeps_static_strings() -> Result<()> {
    let source = r#"#!/usr/bin/env bash
run_steps() {
    echo "$json_file"
    cat "$json_file"
    rm -f "$json_file"
    echo "Repeated Static Error Message"
    echo "Repeated Static Error Message"
}
"#;
    let detections = scan_structure(&[SourceFile::new("scripts/run.sh", source)], &options())?;
    assert!(
        detections.iter().all(|d| !d.message.contains("$json_file")),
        "quoted shell variable expansions must not be flagged as repeated literals: {detections:#?}"
    );
    assert!(
        detections.iter().any(|d| d.kind == Rule::RepeatedLiteral
            && d.message.contains("Repeated Static Error Message")),
        "repeated static shell strings should still be detected: {detections:#?}"
    );
    Ok(())
}

#[test]
fn happy_path_only_tests_ignores_imports_comments_and_fixture_none_but_respects_real_negative_assertions()
-> Result<()> {
    let happy_only_rs = r#"
use anyhow::Error;
// Note: empty and invalid error handling cases omitted here

struct Request {
    name: String,
    note: Option<String>,
}

#[test]
fn creates_first_user() {
    let req = Request { name: "alice".into(), note: None };
    assert_eq!(create_user(req).unwrap(), "alice");
}

#[test]
fn creates_second_user() {
    let req = Request { name: "bob".into(), note: None };
    assert_eq!(create_user(req).unwrap(), "bob");
}

#[test]
fn creates_third_user() {
    let req = Request { name: "carol".into(), note: None };
    assert_eq!(create_user(req).unwrap(), "carol");
}
"#;
    let detections = scan_structure(
        &[SourceFile::new("tests/user_tests.rs", happy_only_rs)],
        &options(),
    )?;
    assert!(
        detections
            .iter()
            .any(|d| d.kind == Rule::HappyPathOnlyTests),
        "Error import, comment text, and Option::None in fixture must not disable happy_path_only_tests: {detections:#?}"
    );

    let with_negative_rs = format!(
        "{happy_only_rs}\n#[test]\nfn fourth_case() {{\n    assert!(create_user_raw(\"\").is_err());\n}}\n"
    );
    let clean = scan_structure(
        &[SourceFile::new("tests/user_tests.rs", &with_negative_rs)],
        &options(),
    )?;
    assert!(
        clean.iter().all(|d| d.kind != Rule::HappyPathOnlyTests),
        "real .is_err() assertion must satisfy happy_path_only_tests: {clean:#?}"
    );

    let happy_only_ts = r#"
import { ApiError } from "./errors";
// null and empty cases omitted
test("creates alpha", () => {
  const payload = { id: "a", extra: null };
  expect(save(payload)).toBe("ok");
});
test("creates beta", () => {
  const payload = { id: "b", extra: null };
  expect(save(payload)).toBe("ok");
});
test("creates gamma", () => {
  const payload = { id: "c", extra: null };
  expect(save(payload)).toBe("ok");
});
"#;
    let ts_detections = scan_structure(
        &[SourceFile::new("tests/orders.test.ts", happy_only_ts)],
        &options(),
    )?;
    assert!(
        ts_detections
            .iter()
            .any(|d| d.kind == Rule::HappyPathOnlyTests),
        "TS ApiError import, comment, and null setup field must not disable happy_path_only_tests: {ts_detections:#?}"
    );
    Ok(())
}

#[test]
fn repeated_literal_catches_domain_magic_strings_and_skips_interpolated_templates_and_fstrings()
-> Result<()> {
    let rust_source = r#"
fn role_a() -> &'static str { "admin" }
fn role_b() -> &'static str { "admin" }
fn state_a() -> &'static str { "pending" }
fn state_b() -> &'static str { "pending" }
fn env_a() -> &'static str { "production" }
fn env_b() -> &'static str { "production" }
"#;
    let detections = scan_structure(&[SourceFile::new("src/domain.rs", rust_source)], &options())?;
    for magic in ["admin", "pending", "production"] {
        assert!(
            detections
                .iter()
                .any(|d| d.kind == Rule::RepeatedLiteral && d.message.contains(magic)),
            "domain magic string `{magic}` must be detected: {detections:#?}"
        );
    }

    let js_source = r#"
function a(user) { return `Hello ${user}`; }
function b(user) { return `Hello ${user}`; }
function c() { return `Repeated Static Template`; }
function d() { return `Repeated Static Template`; }
"#;
    let js_detections = scan_structure(&[SourceFile::new("src/greet.js", js_source)], &options())?;
    assert!(
        js_detections.iter().all(|d| !d.message.contains("${user}")),
        "interpolated JS template strings must be skipped: {js_detections:#?}"
    );
    assert!(
        js_detections
            .iter()
            .any(|d| d.kind == Rule::RepeatedLiteral
                && d.message.contains("Repeated Static Template")),
        "static template strings should still be detected: {js_detections:#?}"
    );

    let py_source = r#"
def a(user):
    return f"Hello {user}"
def b(user):
    return f"Hello {user}"
"#;
    let py_detections = scan_structure(&[SourceFile::new("src/greet.py", py_source)], &options())?;
    assert!(
        py_detections
            .iter()
            .all(|d| d.kind != Rule::RepeatedLiteral),
        "interpolated Python f-strings must be skipped: {py_detections:#?}"
    );
    Ok(())
}

#[test]
fn collects_lean_structure_metrics_types_public_items_imports_and_parameters() {
    let source = r#"import Init
import MyPkg.Alpha
import MyPkg.Beta

structure Config where
  host : String
  port : Nat
  retries : Nat

inductive Mode where
  | fast
  | safe
  | strict

private def internalHelper {α : Type} [Add α] (a b : α) : α :=
  a + b

def evaluate {α : Type} [Add α] (a b c d : Nat) : Nat :=
  if a > 0 && b > 0 then
    match c with
    | 0 => d
    | n + 1 =>
      if n > 2 then
        a + b
      else if n > 1 then
        b + d
      else
        a + d
  else
    0

theorem evaluate_zero : evaluate 0 0 0 0 = 0 := by
  simp [evaluate]
"#;

    let files = vec![SourceFile::new("MyPkg/Core.lean", source)];
    let parsed = parse_source_files(&files).unwrap();
    let metrics = collect_raw_structure_metrics(&parsed);
    assert_eq!(metrics.len(), 1);
    let file = &metrics[0];

    assert_eq!(file.imports, 3);
    assert_eq!(file.public_items, 4);
    assert_eq!(file.types.len(), 2);
    assert_eq!(
        file.types
            .iter()
            .find(|t| t.name == "Config")
            .unwrap()
            .member_count,
        3
    );
    assert_eq!(
        file.types
            .iter()
            .find(|t| t.name == "Mode")
            .unwrap()
            .member_count,
        3
    );

    let helper = file
        .functions
        .iter()
        .find(|f| f.name == "internalHelper")
        .unwrap();
    assert_eq!(helper.parameter_count, 2);

    let eval = file
        .functions
        .iter()
        .find(|f| f.name == "evaluate")
        .unwrap();
    assert_eq!(eval.parameter_count, 4);
    assert!(eval.complexity >= 5, "{eval:?}");
    assert_eq!(eval.nesting_depth, 3, "{eval:?}");
    assert!(file.functions.iter().any(|f| f.name == "evaluate_zero"));
}
