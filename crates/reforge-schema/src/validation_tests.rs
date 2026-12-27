use std::collections::BTreeMap;

use crate::{
    AnalysisCoverage, BaselineComparison, BaselineEntry, BaselineState, CoverageLimitation,
    CoverageStatus, EntityRef, Evidence, Issue, IssueInput, IssueKind, Location, Measurement,
    Producer, REPORT_SCHEMA_VERSION, Report, ReportInput, RuleActivation, RuleExecution, Subject,
    SuppressionSummary, Target, canonical_path, default_provenance,
};

fn single_issue_report(evidence: Vec<Evidence>) -> Report {
    let coverage = BTreeMap::from([(
        "codebase".into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules: BTreeMap::new(),
            limitations: Vec::new(),
        },
    )]);
    let issues = vec![Issue::new(IssueInput {
        kind: IssueKind::Advisory,
        analysis: "codebase".into(),
        family: "reforge.codebase.large_file".into(),
        subject: Subject::File {
            entity: EntityRef::new("file", "./src\\lib.rs", None),
        },
        title: "Large file: src/lib.rs".into(),
        guidance: "Split cohesive responsibilities.".into(),
        evidence,
    })];
    Report::new(ReportInput {
        producer: Producer {
            name: "reforge.analyze".into(),
            version: "1".into(),
            revision: None,
        },
        target: Target {
            root: "/tmp/checkout".into(),
            workspace_identity: "rw5-test".into(),
            source_revision: None,
        },
        provenance: default_provenance(&coverage, &issues),
        suppression: SuppressionSummary::default(),
        coverage,
        issues,
    })
}

fn large_file_report() -> Report {
    single_issue_report(vec![Evidence::new(
        "reforge.codebase.large_file",
        "src/lib.rs",
        "large file",
    )])
}

#[test]
fn canonical_path_preserves_dot_parent_and_absolute_paths() {
    assert_eq!(canonical_path("."), ".");
    assert_eq!(canonical_path("./"), ".");
    assert_eq!(canonical_path("../foo"), "../foo");
    assert_eq!(canonical_path("a/../../foo"), "../foo");
    assert_eq!(canonical_path("/abs/path"), "/abs/path");
    assert_eq!(canonical_path("/abs/../path"), "/path");
    assert_eq!(canonical_path("/"), "/");
    assert_eq!(canonical_path("./src\\lib.rs"), "src/lib.rs");
}

#[test]
fn content_fingerprint_tracks_locations_messages_and_measurements_across_line_shifts() {
    let mut first = Evidence::new("reforge.codebase.large_file", "src/lib.rs", "first message");
    first.locations.push(Location {
        path: "src/lib.rs".into(),
        line: Some(10),
        symbol: Some("alpha".into()),
    });
    first.locations.push(Location {
        path: "src/other.rs".into(),
        line: Some(20),
        symbol: Some("beta".into()),
    });
    first.measurements.push(Measurement {
        name: "file.loc".into(),
        value: 700.0,
        threshold: Some(600.0),
        unit: "lines".into(),
    });
    let mut shifted = first.clone();
    shifted.locations[0].line = Some(99);
    shifted.locations.reverse();
    let a = single_issue_report(vec![first.clone()]);
    let b = single_issue_report(vec![shifted]);
    assert_eq!(
        a.issues[0].content_fingerprint,
        b.issues[0].content_fingerprint
    );

    let mut message_changed = first.clone();
    message_changed.message = "different message".into();
    assert_ne!(
        a.issues[0].content_fingerprint,
        single_issue_report(vec![message_changed]).issues[0].content_fingerprint
    );

    let mut location_changed = first.clone();
    location_changed.locations[1].path = "src/third.rs".into();
    assert_ne!(
        a.issues[0].content_fingerprint,
        single_issue_report(vec![location_changed]).issues[0].content_fingerprint
    );

    let mut measurement_changed = first;
    measurement_changed.measurements[0].value = 701.0;
    assert_ne!(
        a.issues[0].content_fingerprint,
        single_issue_report(vec![measurement_changed]).issues[0].content_fingerprint
    );
}

#[test]
fn rejects_non_finite_measurement_values_and_thresholds() {
    for (value, threshold) in [
        (f64::NAN, None),
        (f64::INFINITY, None),
        (f64::NEG_INFINITY, None),
        (10.0, Some(f64::NAN)),
        (10.0, Some(f64::INFINITY)),
    ] {
        let mut evidence = Evidence::new("reforge.codebase.large_file", "src/lib.rs", "large");
        evidence.measurements.push(Measurement {
            name: "file.loc".into(),
            value,
            threshold,
            unit: "lines".into(),
        });
        let err = single_issue_report(vec![evidence])
            .validate()
            .unwrap_err()
            .to_string();
        assert!(err.contains("non-finite"), "{err}");
    }
}

#[test]
fn validates_suppression_counts_baseline_comparison_and_observed_limitations() {
    let mut bad_suppression = large_file_report();
    bad_suppression.suppression = SuppressionSummary {
        evidence_count: 2,
        by_rule: BTreeMap::from([("reforge.codebase.large_file".into(), 1)]),
    };
    assert!(
        bad_suppression
            .validate()
            .unwrap_err()
            .to_string()
            .contains("does not match sum of by_rule")
    );

    let mut bad_observed = large_file_report();
    bad_observed
        .coverage
        .get_mut("codebase")
        .unwrap()
        .limitations
        .push(CoverageLimitation {
            code: "parse_failure".into(),
            count: 1,
            message: "failed".into(),
        });
    assert!(
        bad_observed
            .validate()
            .unwrap_err()
            .to_string()
            .contains("cannot be observed with non-empty limitations")
    );

    let mut bad_baseline = large_file_report();
    let issue_id = bad_baseline.issues[0].id.clone();
    bad_baseline.baseline_comparison = Some(BaselineComparison {
        issues: BTreeMap::from([(
            issue_id.clone(),
            BaselineEntry {
                state: BaselineState::Absent,
                reason: None,
            },
        )]),
    });
    assert!(
        bad_baseline
            .validate()
            .unwrap_err()
            .to_string()
            .contains("cannot have baseline state `absent`")
    );

    bad_baseline.baseline_comparison = Some(BaselineComparison {
        issues: BTreeMap::from([(
            issue_id,
            BaselineEntry {
                state: BaselineState::Unknown,
                reason: None,
            },
        )]),
    });
    assert!(
        bad_baseline
            .validate()
            .unwrap_err()
            .to_string()
            .contains("must include a non-empty reason")
    );
}

#[test]
fn observed_and_not_applicable_rule_coverage_are_not_comparable() {
    let rule_exec = |status| RuleExecution {
        status,
        maturity: "preview".into(),
        enabled_source: RuleActivation::Enable,
        observations: Vec::new(),
        limitations: Vec::new(),
    };
    let mut baseline = large_file_report();
    baseline.coverage.get_mut("codebase").unwrap().rules.insert(
        "reforge.codebase.large_file".into(),
        rule_exec(CoverageStatus::Observed),
    );
    let mut current = baseline.clone();
    current.issues.clear();
    current.summary.issue_count = 0;
    current.summary.evidence_count = 0;
    current.coverage.get_mut("codebase").unwrap().rules.insert(
        "reforge.codebase.large_file".into(),
        rule_exec(CoverageStatus::NotApplicable),
    );
    let entry = &current.compare_to(&baseline).issues[&baseline.issues[0].id];
    assert_eq!(entry.state, BaselineState::Unknown);
    assert_eq!(entry.reason.as_deref(), Some("coverage_changed"));
}

#[test]
fn partial_unsupported_language_rule_coverage_is_comparable_only_when_unchanged() {
    let unsupported = |count| RuleExecution {
        status: CoverageStatus::Partial,
        maturity: "preview".into(),
        enabled_source: RuleActivation::Enable,
        observations: Vec::new(),
        limitations: vec![CoverageLimitation {
            code: "unsupported_language".into(),
            count,
            message: format!("rule does not analyze {count} source file(s)"),
        }],
    };
    let mut baseline = large_file_report();
    baseline
        .coverage
        .get_mut("codebase")
        .unwrap()
        .rules
        .insert("reforge.codebase.large_file".into(), unsupported(2));

    let same = baseline.clone();
    assert_eq!(
        same.compare_to(&baseline).issues[&baseline.issues[0].id].state,
        BaselineState::Unchanged
    );

    let mut changed_count = baseline.clone();
    changed_count
        .coverage
        .get_mut("codebase")
        .unwrap()
        .rules
        .insert("reforge.codebase.large_file".into(), unsupported(3));
    assert_eq!(
        changed_count.compare_to(&baseline).issues[&baseline.issues[0].id].state,
        BaselineState::Unknown
    );

    let mut parse_failed = baseline.clone();
    parse_failed
        .coverage
        .get_mut("codebase")
        .unwrap()
        .rules
        .get_mut("reforge.codebase.large_file")
        .unwrap()
        .limitations
        .push(CoverageLimitation {
            code: "parse_failure".into(),
            count: 1,
            message: "source files could not be parsed".into(),
        });
    assert_eq!(
        parse_failed.compare_to(&baseline).issues[&baseline.issues[0].id].state,
        BaselineState::Unknown
    );
}

#[test]
fn schema_version_validation_distinguishes_older_and_newer_versions() {
    let mut older = large_file_report();
    older.schema_version = REPORT_SCHEMA_VERSION - 1;
    let older_err = older.validate().unwrap_err().to_string();
    assert!(older_err.contains("older Reforge report schema"));
    assert!(!older_err.contains("Reforge 0.2"));

    let mut newer = large_file_report();
    newer.schema_version = REPORT_SCHEMA_VERSION + 1;
    let newer_err = newer.validate().unwrap_err().to_string();
    assert!(newer_err.contains("newer Reforge report schema"));
    assert!(!newer_err.contains("Reforge 0.2"));
}
