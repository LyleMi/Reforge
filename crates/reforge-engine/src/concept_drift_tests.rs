use super::*;

fn options() -> ConceptDriftOptions {
    ConceptDriftOptions {
        min_repeated_occurrences: 3,
        min_data_shape_occurrences: 2,
        max_dir_files: 16,
        include_test_structure: false,
    }
}

fn has_kind(detections: &[DetectedEvidence], kind: Rule) -> bool {
    detections.iter().any(|detection| detection.kind == kind)
}

fn metric_value(detection: &DetectedEvidence, name: &str) -> Option<usize> {
    detection
        .metrics
        .iter()
        .find(|metric| metric.name.as_str() == name)
        .map(|metric| metric.value)
}

#[test]
fn detects_parallel_implementations_and_shadowed_helpers() {
    let files = vec![
        SourceFile::new(
            "src/feature_a/helpers.ts",
            "export function normalizePattern(input: string) { return input.trim().toLowerCase(); }",
        ),
        SourceFile::new(
            "src/feature_b/helpers.ts",
            "export function normalizePattern(value: string) { return value.trim().toLowerCase(); }",
        ),
        SourceFile::new(
            "src/feature_c/helpers.ts",
            "export function normalizePattern(text: string) { return text.trim().toLowerCase(); }",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());

    let parallel = detections
        .iter()
        .find(|detection| detection.kind == Rule::ParallelImplementation)
        .expect("parallel implementation detection");
    assert_eq!(metric_value(parallel, "group.size"), Some(3));
    assert_eq!(parallel.related_locations.len(), 3);
    assert!(has_kind(&detections, Rule::ShadowedAbstraction));
}

#[test]
fn ignores_function_like_text_inside_string_literals() {
    let files = vec![
        SourceFile::new(
            "src/examples.rs",
            r#"
fn example() {
    let source = "export function normalizePattern(input: string) { return input; }";
}
"#,
        ),
        SourceFile::new(
            "src/normalizer.rs",
            "fn normalize_pattern(input: &str) -> &str { input }",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());

    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::ParallelImplementation),
        "{detections:#?}"
    );
}

#[test]
fn skips_two_cross_file_parallel_implementations_at_default_thresholds() {
    let files = vec![
        SourceFile::new(
            "src/similar_functions.rs",
            "fn adapter_for_path(path: &Path) -> Option<LanguageAdapter> { None }",
        ),
        SourceFile::new(
            "src/structural.rs",
            "fn adapter_for_path(path: &Path) -> Option<LanguageAdapter> { None }",
        ),
    ];
    let mut opts = options();
    opts.min_repeated_occurrences = 4;

    let detections = scan_concept_drift(&files, &opts);

    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::ParallelImplementation),
        "{detections:#?}"
    );
}

#[test]
fn does_not_merge_parallel_implementations_across_language_families() {
    let files = vec![
        SourceFile::new(
            "crates/schema/src/validation.rs",
            "fn validate_issues() {}\nfn validate_issue() {}\n",
        ),
        SourceFile::new(
            "web/report-app/src/reportModel.ts",
            "function validateIssues() { return true; }\n",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());

    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::ParallelImplementation),
        "cross-language functions must not merge into parallel_implementation: {detections:#?}"
    );
}

#[test]
fn detects_duplicate_type_shapes() {
    let files = vec![
        SourceFile::new(
            "src/api/user.ts",
            "interface UserPayload {\n  id: string;\n  email: string;\n  name: string;\n  status: string;\n}",
        ),
        SourceFile::new(
            "src/jobs/user.rs",
            "struct UserRecord {\n    id: String,\n    email: String,\n    name: String,\n    status: String,\n}",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());

    let detection = detections
        .iter()
        .find(|detection| detection.kind == Rule::DuplicateTypeShape)
        .expect("duplicate type shape detection");
    assert_eq!(metric_value(detection, "group.size"), Some(2));
    assert!(detection.message.contains("email"));
}

#[test]
fn detects_duplicate_single_line_type_shapes() {
    let files = vec![
        SourceFile::new(
            "src/api/user.ts",
            "interface UserPayload { id: string; email: string; name: string; status: string }",
        ),
        SourceFile::new(
            "src/jobs/user.rs",
            "struct UserRecord { id: String, email: String, name: String, status: String }",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());

    let detection = detections
        .iter()
        .find(|detection| detection.kind == Rule::DuplicateTypeShape)
        .expect("duplicate type shape detection");
    assert_eq!(metric_value(detection, "group.size"), Some(2));
    assert!(detection.message.contains("email"));
}

#[test]
fn detects_config_key_drift() {
    let files = vec![
        SourceFile::new(
            "src/auth.ts",
            "const AUTH_TOKEN_URL = \"AUTH_TOKEN_URL\";\nconst route = \"/api/login\";",
        ),
        SourceFile::new(
            "src/client.ts",
            "const tokenUrl = process.env.AUTH_TOKEN_URL;\nfetch(\"/api/login\");",
        ),
        SourceFile::new(
            "src/job.ts",
            "let key = \"AUTH_TOKEN_URL\";\nlet route = \"/api/login\";",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());

    let detection = detections
        .iter()
        .find(|detection| detection.kind == Rule::ConfigKeyDrift)
        .expect("config key drift detection");
    assert_eq!(metric_value(detection, "group.size"), Some(3));
    assert!(detection.related_locations.len() >= 3);
}

#[test]
fn ignores_config_keys_inside_comments() {
    let files = vec![
        SourceFile::new("src/auth.ts", "// const token = \"AUTH_TOKEN_URL\";"),
        SourceFile::new("src/client.py", "# route = \"/api/login\""),
        SourceFile::new("src/job.ts", "// fetch(\"/api/login\");"),
    ];

    let detections = scan_concept_drift(&files, &options());

    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::ConfigKeyDrift),
        "{detections:#?}"
    );
}

#[test]
fn detects_fixture_factory_drift_in_tests() {
    let files = vec![
        SourceFile::new(
            "tests/user_a.test.ts",
            "function makeUserFixture() { return { id: \"1\" }; }",
        ),
        SourceFile::new(
            "tests/user_b.test.ts",
            "function makeUserFixture() { return { id: \"2\" }; }",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());

    let detection = detections
        .iter()
        .find(|detection| detection.kind == Rule::FixtureFactoryDrift)
        .expect("fixture factory drift detection");
    assert_eq!(metric_value(detection, "group.size"), Some(2));
    assert_eq!(detection.related_locations.len(), 2);
}

#[test]
fn shared_fixture_factory_definition_with_import_only_callers_does_not_drift() {
    let files = vec![
        SourceFile::new(
            "tests/support/user_fixture.ts",
            "export function makeUserFixture() { return { id: 'shared' }; }",
        ),
        SourceFile::new(
            "tests/user_a.test.ts",
            "import { makeUserFixture } from './support/user_fixture'; test('a', () => makeUserFixture());",
        ),
        SourceFile::new(
            "tests/user_b.test.ts",
            "import { makeUserFixture } from './support/user_fixture'; test('b', () => makeUserFixture());",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());

    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::FixtureFactoryDrift),
        "{detections:#?}"
    );
}

#[test]
fn detects_generic_bucket_directories() {
    let files = vec![
        SourceFile::new(
            "src/utils/auth_token.ts",
            "export function parseAuthToken() {}",
        ),
        SourceFile::new(
            "src/utils/cache_store.ts",
            "export function buildCacheStore() {}",
        ),
        SourceFile::new(
            "src/utils/retry_policy.ts",
            "export function validateRetryPolicy() {}",
        ),
        SourceFile::new(
            "src/utils/route_mapper.ts",
            "export function mapRoutePattern() {}",
        ),
        SourceFile::new(
            "src/utils/audit_sink.ts",
            "export function writeAuditSink() {}",
        ),
    ];

    let detections = scan_concept_drift(&files, &options());

    let detection = detections
        .iter()
        .find(|detection| detection.kind == Rule::GenericBucketDrift)
        .expect("generic bucket detection");
    assert_eq!(detection.path, "src/utils");
    assert!(metric_value(detection, "group.size").unwrap_or_default() >= 4);
    assert_eq!(detection.related_locations.len(), 5);
}

#[test]
fn skips_small_generic_files_with_only_a_few_concepts() {
    let files = vec![SourceFile::new(
        "src/shared/utils.ts",
        r#"
export function parseAuth() {}
export function buildAuth() {}
export function validateAuth() {}
"#,
    )];

    let detections = scan_concept_drift(&files, &options());

    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::GenericBucketDrift),
        "{detections:#?}"
    );
}

const LARGE_GENERIC_RUST_MODULE: &str = r#"
pub fn parse_auth_token() {}
pub fn build_cache_store() {}
pub fn validate_retry_policy() {}
pub fn map_route_pattern() {}
pub fn write_audit_sink() {}
pub fn resolve_workspace_graph() {}
pub fn collect_source_metrics() {}
pub fn render_report_packet() {}
pub fn compare_baseline_state() {}
pub fn verify_release_digest() {}
pub fn summarize_coverage_receipt() {}
pub fn normalize_entity_identity() {}
pub fn project_issue_evidence() {}
pub fn configure_dataflow_search() {}
pub fn load_calibration_manifest() {}
pub fn validate_corpus_license() {}
pub fn create_action_matrix() {}
pub fn inspect_promotion_evidence() {}
"#;

#[test]
fn skips_rust_crate_and_module_entry_files_as_generic_buckets() {
    let files = vec![
        SourceFile::new("crates/example/src/lib.rs", LARGE_GENERIC_RUST_MODULE),
        SourceFile::new("crates/example/src/main.rs", LARGE_GENERIC_RUST_MODULE),
        SourceFile::new("crates/example/src/model/mod.rs", LARGE_GENERIC_RUST_MODULE),
    ];

    let detections = scan_concept_drift(&files, &options());

    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::GenericBucketDrift),
        "{detections:#?}"
    );
}

#[test]
fn detects_real_rust_utils_files_as_generic_buckets() {
    let detections = scan_concept_drift(
        &[SourceFile::new("src/utils.rs", LARGE_GENERIC_RUST_MODULE)],
        &options(),
    );

    assert!(
        detections
            .iter()
            .any(|detection| detection.kind == Rule::GenericBucketDrift),
        "{detections:#?}"
    );
}

#[test]
fn skips_generic_bucket_drift_in_tests_by_default() {
    let files = vec![
        SourceFile::new(
            "tests/utils/auth_token.ts",
            "export function parseAuthToken() {}",
        ),
        SourceFile::new(
            "tests/utils/cache_store.ts",
            "export function buildCacheStore() {}",
        ),
        SourceFile::new(
            "tests/utils/retry_policy.ts",
            "export function validateRetryPolicy() {}",
        ),
        SourceFile::new(
            "tests/utils/route_mapper.ts",
            "export function mapRoutePattern() {}",
        ),
    ];

    let default_detections = scan_concept_drift(&files, &options());
    let mut included_options = options();
    included_options.include_test_structure = true;
    let included_detections = scan_concept_drift(&files, &included_options);

    assert!(
        default_detections
            .iter()
            .all(|detection| detection.kind != Rule::GenericBucketDrift),
        "{default_detections:#?}"
    );
    assert!(has_kind(&included_detections, Rule::GenericBucketDrift));
}

#[test]
fn detects_stale_compatibility_paths_without_exit_boundary() {
    let files = vec![SourceFile::new(
        "src/api/user_legacy.ts",
        r#"
export function mapLegacyUser(payload: LegacyUser) {
  if (payload.v1) {
    return fallbackUserMapper(payload);
  }
  if (payload.v2) {
    return legacyUserMapper(payload);
  }
  return mapCurrentUser(payload);
}
"#,
    )];

    let detections = scan_concept_drift(&files, &options());

    let detection = detections
        .iter()
        .find(|detection| detection.kind == Rule::StaleCompatibilityPath)
        .expect("stale compatibility path detection");
    assert_eq!(detection.path, "src/api/user_legacy.ts");
    assert_eq!(metric_value(detection, "group.size"), Some(3));
    assert_eq!(detection.related_locations.len(), 3);
}

#[test]
fn skips_plain_fallback_helpers_as_stale_compatibility_paths() {
    let files = vec![SourceFile::new(
        "src/api/user_mapper.ts",
        r#"
export function fallbackUserMapper(payload: User) {
  return mapDefaultUser(payload);
}

export function loadFallbackUser(payload: User) {
  return fallbackUserMapper(payload);
}
"#,
    )];

    let detections = scan_concept_drift(&files, &options());

    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::StaleCompatibilityPath),
        "{detections:#?}"
    );
}

#[test]
fn skips_compatibility_paths_with_exit_boundary() {
    let files = vec![SourceFile::new(
        "src/api/user_legacy.ts",
        r#"
// remove after mobile clients migrate to v3
export function mapLegacyUser(payload: LegacyUser) {
  return fallbackUserMapper(payload);
}
"#,
    )];

    let detections = scan_concept_drift(&files, &options());

    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::StaleCompatibilityPath),
        "{detections:#?}"
    );
}

#[test]
fn skips_stale_compatibility_paths_in_tests_by_default() {
    let files = vec![SourceFile::new(
        "tests/api/user_legacy.test.ts",
        r#"
export function mapLegacyUserFixture(payload: LegacyUser) {
  return fallbackUserMapper(payload);
}
"#,
    )];

    let detections = scan_concept_drift(&files, &options());

    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::StaleCompatibilityPath),
        "{detections:#?}"
    );
}

#[test]
fn expires_at_identifier_does_not_suppress_stale_compatibility_path() {
    let files = vec![SourceFile::new(
        "src/api/token_legacy.ts",
        r#"
export function mapLegacyToken(payload: LegacyToken) {
  const expires_at = payload.expires_at;
  if (payload.v1) {
    return fallbackTokenMapper(payload, expires_at);
  }
  if (payload.v2) {
    return legacyTokenMapper(payload, expires_at);
  }
  return mapCurrentToken(payload, expires_at);
}
"#,
    )];

    let detections = scan_concept_drift(&files, &options());
    assert!(
        detections
            .iter()
            .any(|detection| detection.kind == Rule::StaleCompatibilityPath),
        "expires_at code identifier must not suppress StaleCompatibilityPath: {detections:#?}"
    );
}

#[test]
fn two_word_statements_in_methods_are_not_extracted_as_type_shape_fields() {
    let files = vec![
        SourceFile::new(
            "src/a.py",
            r#"
class AlphaService:
    async def run(self):
        await fetch_data()
        raise ValueError("alpha")
        yield result
"#,
        ),
        SourceFile::new(
            "src/b.py",
            r#"
class BetaService:
    async def run(self):
        await load_data()
        raise ValueError("beta")
        yield result
"#,
        ),
    ];

    let detections = scan_concept_drift(&files, &options());
    assert!(
        detections
            .iter()
            .all(|detection| detection.kind != Rule::DuplicateTypeShape),
        "raise/await/yield statements must not be treated as type fields: {detections:#?}"
    );
}
