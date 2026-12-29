use super::*;
use crate::index::{SourceFile, parse_source_files};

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
    assert_eq!(metrics[3].public_items, 4, "{:?}", metrics[3]);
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
