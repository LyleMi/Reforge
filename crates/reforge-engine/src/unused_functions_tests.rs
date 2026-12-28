use super::*;

fn options() -> UnusedFunctionOptions {
    UnusedFunctionOptions {
        include_tests: false,
    }
}

fn unused_names(detections: &[DetectedEvidence]) -> Vec<String> {
    detections
        .iter()
        .filter(|detection| detection.kind == Rule::UnusedFunction)
        .map(|detection| detection.message.clone())
        .collect()
}

#[test]
fn reports_private_rust_functions_without_references() -> Result<()> {
    let source = r#"
fn used() {}

fn dead() {}

pub fn exported() {
    caller();
}

fn caller() {
    used();
}
"#;

    let detections = scan_unused_functions(&[SourceFile::new("src/lib.rs", source)], &options())?;
    let names = unused_names(&detections);

    assert_eq!(detections.len(), 1, "{detections:#?}");
    assert!(names[0].contains("`dead`"));
    assert_eq!(detections[0].line, Some(4));
    assert_eq!(detections[0].metrics[0].name, MetricId::FunctionReferences);
    assert_eq!(detections[0].metrics[0].value, 0);
    Ok(())
}

#[test]
fn counts_only_recognized_rust_serde_callback_paths_as_references() -> Result<()> {
    let source = r#"
fn write_value<S>(value: &String, serializer: S) -> Result<S::Ok, S::Error> where S: serde::Serializer { serializer.serialize_str(value) }
fn read_value<'de, D>(deserializer: D) -> Result<String, D::Error> where D: serde::Deserializer<'de> { String::deserialize(deserializer) }
fn ignored_string() {}

#[derive(serde::Serialize, serde::Deserialize)]
struct Payload {
    #[serde(serialize_with = "crate::write_value", deserialize_with = "read_value")]
    value: String,
    note: &'static str,
}

const NOTE: &str = "ignored_string";
"#;
    let detections = scan_unused_functions(&[SourceFile::new("src/lib.rs", source)], &options())?;
    let names = unused_names(&detections);
    assert!(
        names
            .iter()
            .all(|name| !name.contains("write_value") && !name.contains("read_value")),
        "{detections:#?}"
    );
    assert!(
        names.iter().any(|name| name.contains("ignored_string")),
        "{detections:#?}"
    );
    Ok(())
}

#[test]
fn reports_recursive_function_when_only_self_referenced() -> Result<()> {
    let source = r#"
fn recursive(value: usize) -> usize {
    if value == 0 {
        return 0;
    }
    recursive(value - 1)
}
"#;

    let detections = scan_unused_functions(&[SourceFile::new("src/lib.rs", source)], &options())?;

    assert_eq!(detections.len(), 1, "{detections:#?}");
    assert!(detections[0].message.contains("`recursive`"));
    Ok(())
}

#[test]
fn counts_rust_test_references_but_skips_test_helpers_by_default() -> Result<()> {
    let source = r#"
fn helper() -> usize {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_helper() -> usize {
        2
    }

    #[test]
    fn calls_helper() {
        assert_eq!(helper(), 1);
        assert_eq!(test_helper(), 2);
    }
}
"#;

    let detections = scan_unused_functions(&[SourceFile::new("src/lib.rs", source)], &options())?;

    assert!(detections.is_empty(), "{detections:#?}");
    Ok(())
}

#[test]
fn reports_local_typescript_functions_and_skips_exports() -> Result<()> {
    let source = r#"
export function routeHandler() {
  caller();
}

function usedHelper() {}

function staleHelper() {}

function caller() {
  usedHelper();
}
"#;

    let detections = scan_unused_functions(&[SourceFile::new("src/app.ts", source)], &options())?;

    assert_eq!(detections.len(), 1, "{detections:#?}");
    assert!(detections[0].message.contains("`staleHelper`"));
    Ok(())
}

#[test]
fn skips_public_python_functions_but_reports_private_helpers() -> Result<()> {
    let source = r#"
def route_handler():
    return None

def _unused_helper():
    return None
"#;

    let detections = scan_unused_functions(&[SourceFile::new("src/app.py", source)], &options())?;

    assert_eq!(detections.len(), 1, "{detections:#?}");
    assert!(detections[0].message.contains("`_unused_helper`"));
    Ok(())
}

#[test]
fn reports_unused_csharp_local_functions() -> Result<()> {
    let source = r#"
class Worker {
    void Run() {
        int Used(int value) => value + 1;
        int Stale(int value) => value + 2;
        System.Console.WriteLine(Used(1));
    }
}
"#;

    let detections =
        scan_unused_functions(&[SourceFile::new("src/Worker.cs", source)], &options())?;

    assert_eq!(detections.len(), 1, "{detections:#?}");
    assert!(detections[0].message.contains("`Stale`"));
    Ok(())
}

#[test]
fn isolates_references_by_language_family() -> Result<()> {
    let files = vec![
        SourceFile::new("src/lib.rs", "fn shared_name() {}\n"),
        SourceFile::new("scripts/app.py", "def run():\n    return shared_name()\n"),
    ];

    let detections = scan_unused_functions(&files, &options())?;
    assert_eq!(detections.len(), 1, "{detections:#?}");
    assert!(detections[0].message.contains("`shared_name`"));
    assert_eq!(detections[0].path, "src/lib.rs");
    Ok(())
}

#[test]
fn skips_rust_no_mangle_rstest_and_proptest_functions() -> Result<()> {
    let source = r#"
#[no_mangle]
extern "C" fn ffi_entry() {}

#[unsafe(no_mangle)]
extern "C" fn ffi_entry_2024() {}

#[rstest]
fn parameterized_case() {}

#[proptest]
fn property_case() {}

fn actually_unused() {}
"#;

    let detections = scan_unused_functions(&[SourceFile::new("src/lib.rs", source)], &options())?;
    assert_eq!(detections.len(), 1, "{detections:#?}");
    assert!(detections[0].message.contains("`actually_unused`"));
    Ok(())
}

#[test]
fn reports_unused_csharp_explicit_private_methods_without_unity_special_casing() -> Result<()> {
    let source = r#"
class Service {
    public void Execute() {
        UsedHelper();
    }

    private void UsedHelper() {}

    private void DeadHelper() {}

    private void Awake() {}

    [SerializeField]
    private void AttributedHook() {}
}
"#;

    let detections =
        scan_unused_functions(&[SourceFile::new("src/Service.cs", source)], &options())?;
    assert_eq!(detections.len(), 2, "{detections:#?}");
    assert!(
        detections
            .iter()
            .any(|d| d.message.contains("`DeadHelper`"))
    );
    assert!(
        detections.iter().any(|d| d.message.contains("`Awake`")),
        "Unity lifecycle methods must no longer be exempted: {detections:#?}"
    );
    Ok(())
}

#[test]
fn excludes_definition_names_parameters_and_unrelated_attributes_from_references() -> Result<()> {
    let clean_rust_files = vec![
        SourceFile::new("src/a.rs", "fn orphan_fn() {}\n"),
        SourceFile::new(
            "src/b.rs",
            "fn orphan_fn() {}\nstruct S { orphan_fn: i32 }\npub fn take(orphan_fn: i32) -> i32 { let orphan_fn = 1; 0 }\n",
        ),
    ];
    let clean_rust_detections = scan_unused_functions(&clean_rust_files, &options())?;
    assert_eq!(
        clean_rust_detections.len(),
        2,
        "two dead definitions + struct field + param/let declarations must not mask each other: {clean_rust_detections:#?}"
    );

    let py_files = vec![SourceFile::new(
        "src/app.py",
        r#"
def _orphan():
    return 1

class Runner:
    def run(self, _orphan):
        self._orphan = 2
        return call(_orphan=3)
"#,
    )];
    let py_detections = scan_unused_functions(&py_files, &options())?;
    assert_eq!(
        py_detections.len(),
        1,
        "Python param, self._orphan attribute, and keyword arg must not mask unused _orphan: {py_detections:#?}"
    );
    assert!(py_detections[0].message.contains("`_orphan`"));
    Ok(())
}

#[test]
fn detects_only_unreferenced_private_lean_helpers() -> Result<()> {
    let source = r#"namespace MyPkg

private def unusedHelper (x : Nat) : Nat :=
  x + 1

private def usedDirectly (x : Nat) : Nat :=
  x + 2

private def usedQualified (x : Nat) : Nat :=
  x + 3

@[simp]
private def attrTagged (x : Nat) : Nat :=
  x + 4

def publicEntry (n : Nat) : Nat :=
  usedDirectly n + MyPkg.usedQualified n

end MyPkg
"#;
    let detections =
        scan_unused_functions(&[SourceFile::new("MyPkg/Helpers.lean", source)], &options())?;
    assert_eq!(detections.len(), 1, "{detections:?}");
    assert_eq!(detections[0].kind, Rule::UnusedFunction);
    assert!(
        detections[0].message.contains("unusedHelper"),
        "{:?}",
        detections[0]
    );
    Ok(())
}
