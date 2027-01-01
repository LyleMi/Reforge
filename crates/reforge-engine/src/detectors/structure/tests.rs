use anyhow::Result;

use super::*;
use crate::index::{SourceFile, parse_source_files};

fn collect_full_metrics(parsed: &[ParsedSourceFile]) -> Vec<RawStructureFileMetric> {
    scan_parsed_structure_with_metrics(
        parsed,
        &crate::execution::ThresholdPreset::default().thresholds(),
        StructureMetricsMode::Full,
        |_| false,
    )
    .raw_metrics
    .unwrap()
}

#[test]
fn complexity_and_nesting_handle_else_if_switches_and_closures_across_languages() -> Result<()> {
    let parsed = parse_source_files(&[
        SourceFile::new(
            "src/check.js",
            concat!(
                "function check(a, b, c, d) {\n",
                "  const x = (a + b) + (c && d); const s = a === \"foo && bar\";\n",
                "  try { work(x, s); } catch (e) { recover(e); }\n",
                "  switch (a) { case 1: return 1; case 2: return 2; }\n",
                "  const cb = (y) => { if (y > 0) { if (y < 10) return y; } return 0; };\n",
                "  return cb(0);\n}\n",
            ),
        ),
        SourceFile::new(
            "src/classify.py",
            "def classify(x):\n    if x == 1: return 'one'\n    elif x == 2: return 'two'\n    elif x == 3: return 'three'\n    return 'other'\n",
        ),
        SourceFile::new(
            "src/classify.go",
            concat!(
                "package main\n",
                "func classify(x int) int {\n",
                "\tif x == 1 { return 1 } else if x == 2 { return 2 } else if x == 3 { return 3 }\n",
                "\tfn := func(y int) int { if y > 0 { if y > 10 { return y } }; return 0 }\n",
                "\treturn fn(x)\n}\n",
            ),
        ),
        SourceFile::new(
            "src/S.java",
            "class S { int dispatch(int x) { return switch (x) { case 1 -> 10; case 2 -> 20; default -> 0; }; } }\n",
        ),
        SourceFile::new(
            "src/S.cs",
            "class S { int Dispatch(int x) { return x switch { 1 => 10, 2 => 20, _ => 0 }; } }\n",
        ),
        SourceFile::new(
            "src/d.rs",
            "fn dispatch(x: u8) -> u8 { match x { 1 => 10, 2 => 20, _ => 0 } }\nfn with_closure(xs: &[i32]) -> usize { xs.iter().filter(|x| { if **x > 0 { if **x < 10 { return true; } } false }).count() }\n",
        ),
    ])?;
    let metrics = collect_full_metrics(&parsed);

    let js_check = metrics[0]
        .functions
        .iter()
        .find(|f| f.name == "check")
        .unwrap();
    assert_eq!((js_check.complexity, js_check.nesting_depth), (5, 1));
    let js_cb = metrics[0]
        .functions
        .iter()
        .find(|f| f.name == "cb")
        .unwrap();
    assert_eq!((js_cb.complexity, js_cb.nesting_depth), (3, 2));

    assert_eq!(
        (
            metrics[1].functions[0].complexity,
            metrics[1].functions[0].nesting_depth
        ),
        (4, 1)
    );
    assert_eq!(
        (
            metrics[2].functions[0].complexity,
            metrics[2].functions[0].nesting_depth
        ),
        (6, 2)
    );
    assert_eq!(
        (
            metrics[3].functions[0].complexity,
            metrics[3].functions[0].nesting_depth
        ),
        (4, 1)
    );
    assert_eq!(
        (
            metrics[4].functions[0].complexity,
            metrics[4].functions[0].nesting_depth
        ),
        (4, 1)
    );
    assert_eq!(
        (
            metrics[5].functions[0].complexity,
            metrics[5].functions[0].nesting_depth
        ),
        (4, 1)
    );
    assert_eq!(
        (
            metrics[5].functions[1].complexity,
            metrics[5].functions[1].nesting_depth
        ),
        (3, 2)
    );
    Ok(())
}

#[test]
fn type_metrics_imports_and_public_items_are_accurate_across_languages() -> Result<()> {
    let parsed = parse_source_files(&[
        SourceFile::new(
            "src/service.py",
            "@decorator\ndef exported(x):\n    return x\n@decorator\ndef _priv():\n    return 1\nclass Service:\n    shared = 1\n    def run(self):\n        a = 1; b = 2\n        return a + b\n",
        ),
        SourceFile::new(
            "src/lib.rs",
            concat!(
                "pub struct PublicStruct { pub field: i32 }\n",
                "pub(crate) struct InternalStruct;\n",
                "pub enum Status { Pending, Active, Closed }\n",
                "pub trait Runner { type Output; fn start(&self); fn stop(&self) {} }\n",
                "impl PublicStruct { pub fn first(&self) {} fn second(&self) { const LOCAL: usize = 1; let _ = LOCAL; } }\n",
            ),
        ),
        SourceFile::new(
            "src/app.ts",
            concat!(
                "const fs = require(\"fs\"); import util from \"./util\";\n",
                "export abstract class Holder { value: number = 1; static { const Hidden = class { leaked = 1; }; } handle = (id: string) => id; }\n",
                "const inc = x => x + 1; const gen = function* (a: number) { yield a; };\n",
            ),
        ),
        SourceFile::new(
            "src/Point.java",
            concat!(
                "record Point(int x, int y, String label) {\n",
                "    static { Runnable r = new Runnable() { int leaked = 1; public void run() {} }; }\n",
                "    int area() { return x * y; }\n}\n",
                "public enum Op { ADD, SUB; @Note(\"public\") private void secret() {} public int apply(int a) { try (var r = open()) { if (a > 0) return a; } return 0; } }\n",
            ),
        ),
        SourceFile::new(
            "src/Pair.cs",
            concat!(
                "using System;\nnamespace Demo { using System.Linq;\n",
                "  public record Pair(int A, int B) { public int this[int i] => i; public static Pair operator +(Pair a, Pair b) => a; ~Pair() {} public event System.Action Changed; }\n",
                "  internal class Hidden { public void Ignored() {} }\n",
                "  public interface IRunner { void Execute(); private void Priv() {} }\n}\n",
            ),
        ),
        SourceFile::new(
            "MyPkg/Core.lean",
            concat!(
                "import Init\nimport MyPkg.Alpha\n",
                "structure Config where\n  host : String\n  port : Nat\n",
                "inductive Mode where\n  | fast\n  | safe\n",
                "namespace Outer\n  private def priv (a b : Nat) : Nat := a + b\n  def eval (a b c d : Nat) : Nat := if a > 0 && b > 0 then match c with | 0 => d | _ => a else 0\nend Outer\n",
            ),
        ),
    ])?;
    let m = collect_full_metrics(&parsed);

    assert_eq!(m[0].types[0].member_count, 2);
    assert_eq!(m[0].public_items, 2);

    assert!(
        m[1].types
            .iter()
            .any(|t| t.name == "PublicStruct" && t.member_count == 2)
    );
    assert_eq!(
        m[1].types
            .iter()
            .find(|t| t.name == "Status")
            .unwrap()
            .member_count,
        3
    );
    assert_eq!(
        m[1].types
            .iter()
            .find(|t| t.name == "Runner")
            .unwrap()
            .member_count,
        3
    );
    assert_eq!(m[1].public_items, 3);

    assert_eq!(m[2].imports, 2);
    assert_eq!(
        m[2].types
            .iter()
            .find(|t| t.name == "Holder")
            .unwrap()
            .member_count,
        2
    );
    assert_eq!(
        m[2].functions
            .iter()
            .find(|f| f.name == "inc")
            .unwrap()
            .parameter_count,
        1
    );
    assert_eq!(
        m[2].functions
            .iter()
            .find(|f| f.name == "gen")
            .unwrap()
            .parameter_count,
        1
    );

    assert_eq!(
        m[3].types
            .iter()
            .find(|t| t.name == "Point")
            .unwrap()
            .member_count,
        4
    );
    assert_eq!(m[3].public_items, 4);
    assert_eq!(
        m[3].functions
            .iter()
            .find(|f| f.name == "apply")
            .unwrap()
            .nesting_depth,
        2
    );

    assert_eq!(m[4].imports, 2);
    assert_eq!(
        m[4].types
            .iter()
            .find(|t| t.name == "Pair")
            .unwrap()
            .member_count,
        6
    );
    assert_eq!(m[4].public_items, 6);

    assert_eq!(m[5].imports, 2);
    assert_eq!(m[5].public_items, 3);
    assert_eq!(
        m[5].types
            .iter()
            .find(|t| t.name == "Config")
            .unwrap()
            .member_count,
        2
    );
    assert_eq!(
        m[5].functions
            .iter()
            .find(|f| f.name == "eval")
            .unwrap()
            .parameter_count,
        4
    );
    Ok(())
}

#[test]
fn scan_parsed_structure_filters_wanted_rules_and_excludes_inline_tests() -> Result<()> {
    let py = "def dup(x):\n    if x > 0:\n        if x > 1:\n            return x\n    return 0\ndef dup(x): return x\n";
    let rs = concat!(
        "pub fn prod_api(x: i32, _: u8, Point { x: mx, y: my }: Point) -> i32 { x + mx + my }\n",
        "#[test]\nfn standalone_long_test() {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    assert_eq!(a + b + c, 6);\n}\n",
        "#[cfg(test)] pub fn cfg_test_helper() {}\n",
        "#[cfg(test)] pub mod tests { pub struct Fixture { pub v: i32 } #[test] fn inner() {} }\n",
    );
    let parsed = parse_source_files(&[
        SourceFile::new("src/mod.py", py),
        SourceFile::new("src/lib.rs", rs),
    ])?;
    let opts = ThresholdSettings {
        max_file_lines: 2_000,
        max_function_lines: 3,
        max_function_complexity: 2,
        max_nesting_depth: 1,
        max_type_lines: 50,
        max_type_members: 50,
    };

    let only_redef =
        scan_parsed_structure_with_metrics(&parsed, &opts, StructureMetricsMode::None, |r| {
            r == Rule::RedefinedName
        });
    assert_eq!(only_redef.detections.len(), 1);
    assert_eq!(only_redef.detections[0].kind, Rule::RedefinedName);

    let rs_out =
        scan_parsed_structure_with_metrics(&parsed[1..], &opts, StructureMetricsMode::Full, |_| {
            true
        });
    assert!(rs_out.detections.is_empty(), "{:?}", rs_out.detections);
    let file = &rs_out.raw_metrics.unwrap()[0];
    assert_eq!(file.public_items, 1);
    let prod = file
        .functions
        .iter()
        .find(|f| f.name == "prod_api")
        .unwrap();
    assert!(!prod.is_test && prod.parameter_count == 3);
    for name in ["standalone_long_test", "cfg_test_helper", "inner"] {
        assert!(
            file.functions
                .iter()
                .find(|f| f.name == name)
                .unwrap()
                .is_test
        );
    }
    assert!(
        file.types
            .iter()
            .find(|t| t.name == "Fixture")
            .unwrap()
            .is_test
    );
    Ok(())
}
