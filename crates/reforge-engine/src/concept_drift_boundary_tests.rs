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
        SourceFile::new("src/a.ts", "export function a() { return fs.writfile('a'); }"),
        SourceFile::new("src/b.ts", "export function b() { return fs.writfile('b'); }"),
        SourceFile::new("src/c.ts", "export function c() { return fs.writfile('c'); }"),
        SourceFile::new("src/d.ts", "export function d() { return fs.writfile('d'); }"),
    ];
    assert_no_boundary_bypass(&typo_only);
}
