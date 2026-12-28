use super::*;

fn options() -> ConceptDriftOptions {
    ConceptDriftOptions {
        min_repeated_occurrences: 3,
        min_data_shape_occurrences: 2,
        max_dir_files: 16,
        include_test_structure: false,
    }
}

#[test]
fn detects_adapter_boundary_bypasses_when_boundary_exists() {
    let files = vec![
        SourceFile::new(
            "src/http/client.ts",
            "export function request() { return fetch('/api/users'); }",
        ),
        SourceFile::new(
            "src/features/users.ts",
            "export function loadUsers() { return fetch('/api/users'); }",
        ),
        SourceFile::new(
            "src/jobs/sync.ts",
            "export function syncUsers() { return axios.get('/api/users'); }",
        ),
        SourceFile::new(
            "src/reports/users.ts",
            "export function reportUsers() { return fetch('/api/users'); }",
        ),
        SourceFile::new(
            "src/workers/users.ts",
            "export function refreshUsers() { return fetch('/api/users'); }",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());

    let detection = detections
        .iter()
        .find(|detection| detection.kind == Rule::AdapterBoundaryBypass)
        .expect("adapter bypass detection");
    assert_eq!(
        detection
            .metrics
            .iter()
            .find(|metric| metric.name.as_str() == "group.size")
            .map(|metric| metric.value),
        Some(4)
    );
    assert_eq!(detection.related_locations.len(), 4);
}

#[test]
fn test_only_boundary_does_not_enable_production_bypass_detection() {
    let files = vec![
        SourceFile::new(
            "src/structural_tests/file_signals.rs",
            "fn file_adapter() {}",
        ),
        SourceFile::new("src/a.rs", "fn a() { std::fs::read(\"a\"); }"),
        SourceFile::new("src/b.rs", "fn b() { std::fs::read(\"b\"); }"),
        SourceFile::new("src/c.rs", "fn c() { std::fs::read(\"c\"); }"),
        SourceFile::new("src/d.rs", "fn d() { std::fs::read(\"d\"); }"),
    ];

    assert_no_boundary_bypass(&files);
}

#[test]
fn boundary_in_another_workspace_package_does_not_create_bypasses() {
    let files = vec![
        SourceFile::new(
            "tools/workflow/src/storage.rs",
            "fn save() { std::fs::write(\"state\", \"value\"); }",
        ),
        SourceFile::new("crates/engine/src/a.rs", "fn a() { std::fs::read(\"a\"); }"),
        SourceFile::new("crates/engine/src/b.rs", "fn b() { std::fs::read(\"b\"); }"),
        SourceFile::new("crates/engine/src/c.rs", "fn c() { std::fs::read(\"c\"); }"),
        SourceFile::new("crates/engine/src/d.rs", "fn d() { std::fs::read(\"d\"); }"),
    ];

    assert_no_boundary_bypass(&files);
}

#[test]
fn generic_file_names_do_not_establish_a_filesystem_boundary() {
    let files = vec![
        SourceFile::new(
            "crates/engine/src/detectors/duplicate_files.rs",
            "fn find_duplicates() {}",
        ),
        SourceFile::new("crates/engine/src/a.rs", "fn a() { std::fs::read(\"a\"); }"),
        SourceFile::new("crates/engine/src/b.rs", "fn b() { std::fs::read(\"b\"); }"),
        SourceFile::new("crates/engine/src/c.rs", "fn c() { std::fs::read(\"c\"); }"),
        SourceFile::new("crates/engine/src/d.rs", "fn d() { std::fs::read(\"d\"); }"),
    ];

    assert_no_boundary_bypass(&files);
}

#[test]
fn skips_adapter_boundary_bypasses_in_support_scripts() {
    let files = vec![
        SourceFile::new(
            "src/shared/file-utils.ts",
            "export function readFile(path: string) { return path; }",
        ),
        SourceFile::new(
            "scripts/import-fixtures.ts",
            "export function importFixtures() { return fs.readFileSync('fixtures.json', 'utf-8'); }",
        ),
        SourceFile::new(
            "scripts/export-fixtures.ts",
            "export function exportFixtures() { return fs.writeFileSync('fixtures.json', '{}'); }",
        ),
    ];

    assert_no_boundary_bypass(&files);
}

#[test]
fn skips_differential_and_oracle_operational_harnesses() {
    let files = vec![
        SourceFile::new(
            "src/shared/file-utils.ts",
            "export function readFile(path: string) { return path; }",
        ),
        SourceFile::new(
            "tools/differential.sh",
            "function compare_outputs() { fs.readFileSync('actual.json'); }",
        ),
        SourceFile::new(
            "benches/oracle.ps1",
            "function Invoke-Oracle { fs.readFileSync('expected.json'); }",
        ),
        SourceFile::new(
            "benchmarks/differential.ts",
            "export function differentialRun() { return fs.readFileSync('result.json'); }",
        ),
        SourceFile::new(
            "scripts/oracle.py",
            "def oracle_result(): return fs.readFileSync('golden.json')",
        ),
    ];

    assert_no_boundary_bypass(&files);
}

#[test]
fn skips_adapter_boundary_bypasses_in_cli_entrypoints() {
    let files = vec![
        SourceFile::new(
            "src/shared/logger.ts",
            "export function logInfo(message: string) { return message; }",
        ),
        SourceFile::new(
            "src/cli/import.ts",
            "export function importData() { console.log('import'); }",
        ),
        SourceFile::new(
            "src/cli/export.ts",
            "export function exportData() { console.log('export'); }",
        ),
        SourceFile::new(
            "src/cli/check.ts",
            "export function checkData() { console.log('check'); }",
        ),
    ];

    assert_no_boundary_bypass(&files);
}

fn assert_no_boundary_bypass(files: &[SourceFile]) {
    let detections = scan_concept_drift(files, &options());
    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::AdapterBoundaryBypass),
        "{detections:#?}"
    );
}

#[test]
fn detects_fs_write_file_bypasses_and_does_not_match_typo_writfile() {
    let files = vec![
        SourceFile::new(
            "src/storage/files.ts",
            "export function save(p: string, d: string) { return fs.writeFile(p, d); }",
        ),
        SourceFile::new(
            "src/a.ts",
            "export function a() { return fs.writeFile('a.json', '{}'); }",
        ),
        SourceFile::new(
            "src/b.ts",
            "export function b() { return fs.writeFile('b.json', '{}'); }",
        ),
        SourceFile::new(
            "src/c.ts",
            "export function c() { return fs.writeFile('c.json', '{}'); }",
        ),
        SourceFile::new(
            "src/d.ts",
            "export function d() { return fs.writeFile('d.json', '{}'); }",
        ),
    ];
    let detections = scan_concept_drift(&files, &options());
    assert!(
        detections
            .iter()
            .any(|d| d.kind == Rule::AdapterBoundaryBypass),
        "fs.writeFile bypasses should be detected: {detections:#?}"
    );

    let typo_only = vec![
        SourceFile::new(
            "src/storage/files.ts",
            "export function save(p: string, d: string) { return fs.writeFile(p, d); }",
        ),
        SourceFile::new(
            "src/a.ts",
            "export function a() { return fs.writfile('a'); }",
        ),
        SourceFile::new(
            "src/b.ts",
            "export function b() { return fs.writfile('b'); }",
        ),
        SourceFile::new(
            "src/c.ts",
            "export function c() { return fs.writfile('c'); }",
        ),
        SourceFile::new(
            "src/d.ts",
            "export function d() { return fs.writfile('d'); }",
        ),
    ];
    assert_no_boundary_bypass(&typo_only);
}

#[test]
fn package_prefix_isolates_packages_apps_services_and_src_subprojects() {
    let files = vec![
        SourceFile::new(
            "packages/auth/src/storage.ts",
            "export function save(p: string, d: string) { return fs.writeFile(p, d); }",
        ),
        SourceFile::new(
            "packages/billing/src/a.ts",
            "export function a() { return fs.writeFile('a', '{}'); }",
        ),
        SourceFile::new(
            "packages/billing/src/b.ts",
            "export function b() { return fs.writeFile('b', '{}'); }",
        ),
        SourceFile::new(
            "packages/billing/src/c.ts",
            "export function c() { return fs.writeFile('c', '{}'); }",
        ),
        SourceFile::new(
            "packages/billing/src/d.ts",
            "export function d() { return fs.writeFile('d', '{}'); }",
        ),
    ];
    assert_no_boundary_bypass(&files);

    assert_eq!(
        package_prefix(Path::new("packages/auth/src/a.ts")).as_deref(),
        Some("packages/auth")
    );
    assert_eq!(
        package_prefix(Path::new("services/orders/main.go")).as_deref(),
        Some("services/orders")
    );
    assert_eq!(
        package_prefix(Path::new("apps/web/src/index.ts")).as_deref(),
        Some("apps/web")
    );
    assert_eq!(
        package_prefix(Path::new("libs/core/lib.py")).as_deref(),
        Some("libs/core")
    );
    assert_eq!(
        package_prefix(Path::new("modules/users/a.py")).as_deref(),
        Some("modules/users")
    );
    assert_eq!(
        package_prefix(Path::new("backend/src/a.ts")).as_deref(),
        Some("backend/src")
    );
    assert_eq!(
        package_prefix(Path::new("src/http/client.ts")).as_deref(),
        Some("src")
    );
}

#[test]
fn production_oracle_and_differential_modules_are_not_exempt_from_boundary_bypass() {
    let files = vec![
        SourceFile::new(
            "src/http/client.ts",
            "export function request() { return fetch('/api/price'); }",
        ),
        SourceFile::new(
            "src/pricing/oracle.ts",
            "export function fetchQuote() { return fetch('/api/quote'); }",
        ),
        SourceFile::new(
            "src/pricing/differential.ts",
            "export function fetchDiff() { return fetch('/api/diff'); }",
        ),
        SourceFile::new(
            "src/pricing/feed.ts",
            "export function fetchFeed() { return fetch('/api/feed'); }",
        ),
        SourceFile::new(
            "src/pricing/spot.ts",
            "export function fetchSpot() { return fetch('/api/spot'); }",
        ),
    ];
    let detections = scan_concept_drift(&files, &options());
    let bypass = detections
        .iter()
        .find(|d| d.kind == Rule::AdapterBoundaryBypass)
        .expect("production oracle.ts and differential.ts must not be skipped");
    assert_eq!(bypass.related_locations.len(), 4);
}

#[test]
fn quote_aware_comment_stripping_brace_delta_and_generics_pub_crate_extraction() {
    assert_eq!(
        strip_line_comment(r#"const URL = "https://api.example.com/v1/orders"; // comment"#).trim(),
        r#"const URL = "https://api.example.com/v1/orders";"#
    );
    assert_eq!(
        strip_line_comment("#[derive(Debug, Clone)] // attr comment").trim(),
        "#[derive(Debug, Clone)]"
    );
    assert_eq!(
        strip_line_comment(r##"let s = r#"hello # not comment // still string"#;"##).trim(),
        r##"let s = r#"hello # not comment // still string"#;"##
    );

    assert_eq!(brace_delta("let open = '{';"), 0);
    assert_eq!(brace_delta(r##"let s = r#"{ not a brace {"#;"##), 0);
    assert_eq!(brace_delta("pub(crate) struct Pair<'a, 'b> {"), 1);

    let files = vec![
        SourceFile::new(
            "src/orders/a.rs",
            r#"
#[derive(Debug)]
pub(crate) struct OrderPayload<T>
where
    T: Clone,
{
    pub(crate) id: String,
    pub email: String,
    pub status: String,
    pub payload: T,
}
pub(crate) fn normalize_invoice_date<T>(value: T) -> T { value }
"#,
        ),
        SourceFile::new(
            "src/billing/b.rs",
            r#"
pub(crate) struct BillingPayload<'a, T> {
    pub(crate) id: &'a str,
    pub email: String,
    pub status: String,
    pub payload: T,
}
pub(crate) fn normalize_invoice_date<T>(value: T) -> T { value }
"#,
        ),
        SourceFile::new(
            "src/shared/date_utils.rs",
            "pub fn normalize_invoice_date<T>(value: T) -> T { value }\n",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());
    assert!(
        detections
            .iter()
            .any(|d| d.kind == Rule::DuplicateTypeShape),
        "pub(crate) generic structs with multi-line where clause must match DuplicateTypeShape: {detections:#?}"
    );
    assert!(
        detections
            .iter()
            .any(|d| d.kind == Rule::ParallelImplementation),
        "pub(crate) generic functions must match ParallelImplementation: {detections:#?}"
    );
    assert!(
        detections
            .iter()
            .any(|d| d.kind == Rule::ShadowedAbstraction),
        "local helpers in orders/a.rs and billing/b.rs shadowing shared/date_utils.rs must trigger ShadowedAbstraction: {detections:#?}"
    );
}

#[test]
fn shadowed_abstraction_catches_local_feature_helper_duplicating_shared_abstraction() {
    let files = vec![
        SourceFile::new(
            "src/shared/format_helpers.ts",
            "export function formatInvoiceDate(ts: number) { return String(ts); }\n",
        ),
        SourceFile::new(
            "src/billing/checkout.ts",
            "function formatInvoiceDate(ts: number) { return String(ts); }\n",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());
    let shadowed = detections
        .iter()
        .find(|d| d.kind == Rule::ShadowedAbstraction)
        .expect("local checkout.ts helper shadowing shared abstraction must be detected");
    assert_eq!(shadowed.related_locations.len(), 2);
}
