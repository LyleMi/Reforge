use super::*;
use crate::model::{DetectedMeasurement, DetectedSubject, MetricId};

fn large_file_detection(path: &str, line: usize) -> DetectedEvidence {
    DetectedEvidence {
        semantic_anchor: format!("file:{path}"),
        kind: Rule::LargeFile,
        subject: DetectedSubject::File,
        language: "rust".into(),
        path: path.into(),
        line: Some(line),
        metrics: vec![DetectedMeasurement::threshold(
            MetricId::FileLoc,
            900,
            800,
            "lines",
        )],
        message: "large file".into(),
        related_locations: Vec::new(),
    }
}

#[test]
fn reads_in_memory_sources_ignores_strings_and_matches_comments() {
    let sources = vec![
        SourceFile::new(
            "src/string_only.rs",
            "const S: &str = \"// reforge:ignore-file\";\nfn f() {}\n",
        ),
        SourceFile::new(
            "src/commented.rs",
            "/* reforge:ignore-file large_file */\nfn f() {}\n",
        ),
        SourceFile::new(
            "src/python.py",
            "s = '# reforge:ignore-file'\n# reforge:ignore-next-line large_file\nx = 1\n",
        ),
        SourceFile::new(
            "src/LeanInline.lean",
            "def x' := `Nat.add -- reforge:ignore large_file\n",
        ),
        SourceFile::new(
            "src/LeanBlock.lean",
            "/- reforge:ignore-file large_file -/\ndef ok := 1\n",
        ),
    ];

    let mut detections = vec![
        large_file_detection("src/string_only.rs", 1),
        large_file_detection("src/commented.rs", 1),
        large_file_detection("src/python.py", 3),
        large_file_detection("src/LeanInline.lean", 1),
        large_file_detection("src/LeanBlock.lean", 1),
    ];

    let telemetry = apply_detection_controls(
        &mut detections,
        &sources,
        &[],
        Path::new("/nonexistent"),
        &[],
    )
    .unwrap();
    assert_eq!(telemetry.suppression_summary.suppressed_count, 4);
    assert_eq!(detections.len(), 1);
    assert_eq!(detections[0].path, "src/string_only.rs");
}

#[test]
fn rejects_unknown_inline_rule_names_even_without_detections_in_file() {
    let sources = vec![SourceFile::new(
        "src/typo.rs",
        "// reforge:ignore-file largefile\nfn f() {}\n",
    )];
    let mut detections = Vec::new();
    let err = apply_detection_controls(
        &mut detections,
        &sources,
        &[],
        Path::new("/nonexistent"),
        &[],
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("unknown detection kind 'largefile'"), "{err}");
}

#[test]
fn tracks_stale_unused_config_suppressions_and_omits_matched_ones() {
    let sources = vec![SourceFile::new("src/big.rs", "fn f() {}\n")];
    let mut detections = vec![large_file_detection("src/big.rs", 1)];
    let config_suppressions = vec![
        ConfigSuppression {
            rule: Some("reforge.codebase.large_file".into()),
            kind: Some("large_file".into()),
            path: "src/big.rs".into(),
            line: None,
            reason: "matched".into(),
        },
        ConfigSuppression {
            rule: Some("reforge.codebase.large_file".into()),
            kind: Some("large_file".into()),
            path: "src/deleted.rs".into(),
            line: Some(12),
            reason: "stale".into(),
        },
    ];

    let telemetry = apply_detection_controls(
        &mut detections,
        &sources,
        &[],
        Path::new("/nonexistent"),
        &config_suppressions,
    )
    .unwrap();

    assert!(detections.is_empty());
    assert_eq!(telemetry.suppression_summary.suppressed_count, 1);
    assert_eq!(
        telemetry
            .suppression_summary
            .unused_config_suppressions
            .len(),
        1
    );
    assert_eq!(
        telemetry.suppression_summary.unused_config_suppressions[0].label,
        "reforge.codebase.large_file @ src/deleted.rs:12"
    );
    assert_eq!(
        telemetry.suppression_summary.unused_config_suppressions[0].rule,
        Some(Rule::LargeFile)
    );
}

#[test]
fn ignores_explanatory_prose_mentioning_reforge_ignore_in_comments() {
    let sources = vec![SourceFile::new(
        "src/docs.rs",
        "// explains why reforge:ignore-file foo is disallowed here\nfn f() {}\n",
    )];
    let mut detections = vec![large_file_detection("src/docs.rs", 1)];
    let telemetry = apply_detection_controls(
        &mut detections,
        &sources,
        &[],
        Path::new("/nonexistent"),
        &[],
    )
    .unwrap();
    assert_eq!(telemetry.suppression_summary.suppressed_count, 0);
    assert_eq!(detections.len(), 1);
}
