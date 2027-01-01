use super::*;
use crate::model::{DetectedMeasurement, DetectedSubject, MetricId};

fn detection(kind: Rule, path: &str, line: usize) -> DetectedEvidence {
    DetectedEvidence {
        semantic_anchor: format!("file:{path}"),
        kind,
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

fn cfg_supp(rule: Rule, path: &str, line: Option<usize>, reason: &str) -> ConfigSuppression {
    ConfigSuppression {
        rule,
        path: path.into(),
        line,
        reason: reason.into(),
    }
}

fn run_controls(
    detections: &mut Vec<DetectedEvidence>,
    sources: &[(&str, &str)],
    root: &str,
    config_suppressions: &[ConfigSuppression],
) -> Result<DetectionControlTelemetry> {
    let files: Vec<SourceFile> = sources.iter().map(|(p, s)| SourceFile::new(p, s)).collect();
    apply_detection_controls(
        detections,
        &files,
        &[],
        Path::new(root),
        config_suppressions,
    )
}

#[test]
fn matches_inline_comments_config_suppressions_and_rejects_malformed_directives() {
    let sources = [
        (
            "src/str.rs",
            "const S: &str = \"// reforge:ignore-file\";\nfn f() {}\n",
        ),
        (
            "src/c.rs",
            "/* reforge:ignore-file large_file */\nfn f() {}\n",
        ),
        (
            "src/p.py",
            "s = '# reforge:ignore-file'\n# reforge:ignore-next-line large_file\nx = 1\n",
        ),
        (
            "src/L.lean",
            "def x' := `Nat.add -- reforge:ignore large_file\n",
        ),
        (
            "src/multi.rs",
            "fn f() {} // reforge:ignore large_file, long_function -- legacy; reforge:check\n",
        ),
        (
            "src/semi.rs",
            "fn f() {} // reforge:ignore large_file; reforge:ignore duplicate_file\n",
        ),
        (
            "src/prose.rs",
            "// explains why reforge:ignore-file foo is disallowed\nfn f() {}\n",
        ),
    ];
    let mut dets = vec![
        detection(Rule::LargeFile, "src/str.rs", 1),
        detection(Rule::LargeFile, "src/c.rs", 1),
        detection(Rule::LargeFile, "src/p.py", 3),
        detection(Rule::LargeFile, "src/L.lean", 1),
        detection(Rule::LargeFile, "src/multi.rs", 1),
        detection(Rule::LongFunction, "src/multi.rs", 1),
        detection(Rule::LargeFile, "src/semi.rs", 1),
        detection(Rule::DuplicateFile, "src/semi.rs", 1),
        detection(Rule::LargeFile, "src/prose.rs", 1),
    ];
    let t = run_controls(&mut dets, &sources, "/nonexistent", &[]).unwrap();
    assert_eq!(t.suppression_summary.suppressed_count, 7);
    let remaining: Vec<&str> = dets.iter().map(|d| d.path.as_str()).collect();
    assert_eq!(remaining, vec!["src/str.rs", "src/prose.rs"]);

    // Config suppressions: stale tracking + Windows verbatim root matching.
    let mut cfg_dets = vec![detection(Rule::LargeFile, r"\\?\C:\Repo\src\big.rs", 1)];
    let supps = [
        cfg_supp(Rule::LargeFile, "src/big.rs", None, "matched"),
        cfg_supp(Rule::LargeFile, "src/deleted.rs", Some(12), "stale"),
    ];
    let ct = run_controls(
        &mut cfg_dets,
        &[("src/big.rs", "fn f() {}\n")],
        r"c:\repo",
        &supps,
    )
    .unwrap();
    assert!(cfg_dets.is_empty() && ct.suppression_summary.suppressed_count == 1);
    assert_eq!(ct.suppression_summary.unused_config_suppressions.len(), 1);
    assert_eq!(
        ct.suppression_summary.unused_config_suppressions[0].label,
        "reforge.codebase.large_file @ src/deleted.rs:12"
    );

    for (src, expected) in [
        (
            "// reforge:ignore-file largefile\nfn f() {}\n",
            "unknown detection kind 'largefile'",
        ),
        (
            "fn f() {} // reforge:ignore large_file long_function\n",
            "unexpected trailing token 'long_function'",
        ),
        (
            "// reforge:ignore-next-line-typo large_file\nfn f() {}\n",
            "unknown reforge directive 'reforge:ignore-next-line-typo'",
        ),
    ] {
        let mut empty = Vec::new();
        let err = run_controls(&mut empty, &[("src/bad.rs", src)], "/nonexistent", &[])
            .unwrap_err()
            .to_string();
        assert!(err.contains(expected), "{src} -> {err}");
    }
}
