use std::collections::BTreeMap;

use crate::{
    AnalysisCoverage, BaselineComparison, BaselineEntry, BaselineState, CapabilityReceipt,
    CoverageLimitation, CoverageStatus, EntityRef, Evidence, Issue, IssueInput, IssueKind,
    LanguageCoverage, Location, Measurement, Producer, REPORT_SCHEMA_VERSION, Report, ReportInput,
    RuleActivation, RuleExecution, RuleMaturity, Subject, SuppressionSummary, Target,
    ThresholdComparison, canonical_path, content_fingerprint, default_provenance,
};

fn observed_rule() -> RuleExecution {
    RuleExecution {
        status: CoverageStatus::Observed,
        maturity: RuleMaturity::Preview,
        enabled_source: RuleActivation::Enable,
        observations: Vec::new(),
        limitations: Vec::new(),
    }
}

fn single_issue_report(evidence: Vec<Evidence>) -> Report {
    let mut rules = BTreeMap::new();
    for item in &evidence {
        rules.entry(item.rule.clone()).or_insert_with(observed_rule);
    }
    let coverage = BTreeMap::from([(
        "codebase".into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules,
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
fn canonical_path_preserves_dot_parent_windows_drive_unc_and_absolute_paths() {
    assert_eq!(canonical_path("."), ".");
    assert_eq!(canonical_path("./"), ".");
    assert_eq!(canonical_path("../foo"), "../foo");
    assert_eq!(canonical_path("a/../../foo"), "../foo");
    assert_eq!(canonical_path("/abs/path"), "/abs/path");
    assert_eq!(canonical_path("/abs/../path"), "/path");
    assert_eq!(canonical_path("/"), "/");
    assert_eq!(canonical_path("./src\\lib.rs"), "src/lib.rs");
    assert_eq!(canonical_path(r"C:\..\other"), "C:/other");
    assert_eq!(canonical_path(r"C:\repo\a\..\b.rs"), "C:/repo/b.rs");
    assert_eq!(
        canonical_path(r"\\server\share\a\..\b.rs"),
        "//server/share/b.rs"
    );
    assert_eq!(
        canonical_path(r"\\server\share\..\..\b.rs"),
        "//server/share/b.rs"
    );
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
        comparison: Some(ThresholdComparison::Gt),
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

    let mut measurement_changed = first.clone();
    measurement_changed.measurements[0].value = 701.0;
    assert_ne!(
        a.issues[0].content_fingerprint,
        single_issue_report(vec![measurement_changed]).issues[0].content_fingerprint
    );

    let mut comparison_gte = first.clone();
    comparison_gte.measurements[0].comparison = Some(ThresholdComparison::Gte);
    let mut comparison_lt = first.clone();
    comparison_lt.measurements[0].comparison = Some(ThresholdComparison::Lt);
    let mut comparison_none = first;
    comparison_none.measurements[0].comparison = None;
    let fp_gt = a.issues[0].content_fingerprint.clone();
    let fp_gte = single_issue_report(vec![comparison_gte]).issues[0]
        .content_fingerprint
        .clone();
    let fp_lt = single_issue_report(vec![comparison_lt]).issues[0]
        .content_fingerprint
        .clone();
    let fp_none = single_issue_report(vec![comparison_none]).issues[0]
        .content_fingerprint
        .clone();
    assert_ne!(fp_gt, fp_gte);
    assert_ne!(fp_gt, fp_lt);
    assert_ne!(fp_gt, fp_none);
    assert_ne!(fp_gte, fp_lt);
    assert_ne!(fp_gte, fp_none);
    assert_ne!(fp_lt, fp_none);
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
            comparison: None,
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
fn rejects_measurement_comparison_without_threshold() {
    for comparison in [
        ThresholdComparison::Gt,
        ThresholdComparison::Gte,
        ThresholdComparison::Lt,
    ] {
        let mut evidence = Evidence::new("reforge.codebase.large_file", "src/lib.rs", "large");
        evidence.measurements.push(Measurement {
            name: "file.loc".into(),
            value: 700.0,
            threshold: None,
            comparison: Some(comparison),
            unit: "lines".into(),
        });
        let err = single_issue_report(vec![evidence])
            .validate()
            .unwrap_err()
            .to_string();
        assert!(err.contains("comparison without a threshold"), "{err}");
    }
}

#[test]
fn validates_location_paths() {
    for bad_path in ["", "   ", "./src\\lib.rs", "src//lib.rs", "src/a/../lib.rs"] {
        let mut loc_ev = Evidence::new("reforge.codebase.large_file", "src/lib.rs", "large");
        loc_ev.locations.push(Location {
            path: bad_path.into(),
            line: Some(1),
            symbol: None,
        });
        let err = single_issue_report(vec![loc_ev])
            .validate()
            .unwrap_err()
            .to_string();
        assert!(err.contains("evidence location path"), "{bad_path}: {err}");
    }
}

#[test]
fn validates_evidence_rules_exist_in_coverage_and_are_active_and_supported() {
    let mut missing_rule = large_file_report();
    missing_rule
        .coverage
        .get_mut("codebase")
        .unwrap()
        .rules
        .clear();
    assert!(
        missing_rule
            .validate()
            .unwrap_err()
            .to_string()
            .contains("absent from coverage")
    );

    let mut disabled_rule = large_file_report();
    disabled_rule
        .coverage
        .get_mut("codebase")
        .unwrap()
        .rules
        .get_mut("reforge.codebase.large_file")
        .unwrap()
        .enabled_source = RuleActivation::Disabled;
    assert!(
        disabled_rule
            .validate()
            .unwrap_err()
            .to_string()
            .contains("disabled in coverage")
    );

    let mut unsupported_rule = large_file_report();
    unsupported_rule
        .coverage
        .get_mut("codebase")
        .unwrap()
        .rules
        .get_mut("reforge.codebase.large_file")
        .unwrap()
        .status = CoverageStatus::Unsupported;
    assert!(
        unsupported_rule
            .validate()
            .unwrap_err()
            .to_string()
            .contains("unsupported coverage")
    );
}

#[test]
fn validates_strict_lowercase_hex_format_for_issue_and_evidence_ids() {
    for bad_hex in [
        "nothex0123456789abcd",
        "ABCDEF0123456789abcd",
        "0123456789abcdef",
        "0123456789abcdef01234",
    ] {
        let mut bad_ev = large_file_report();
        bad_ev.issues[0].evidence[0].id = format!("re7-{bad_hex}");
        bad_ev.issues[0].content_fingerprint = content_fingerprint(&bad_ev.issues[0]);
        assert!(
            bad_ev
                .validate()
                .unwrap_err()
                .to_string()
                .contains("valid schema 28 evidence ID"),
            "expected re7-{bad_hex} to fail"
        );

        let mut bad_issue = large_file_report();
        bad_issue.issues[0].id = format!("ri7-{bad_hex}");
        assert!(
            bad_issue
                .validate()
                .unwrap_err()
                .to_string()
                .contains("valid schema 28 issue ID"),
            "expected ri7-{bad_hex} to fail"
        );

        let mut bad_baseline = large_file_report();
        let present_id = bad_baseline.issues[0].id.clone();
        bad_baseline.baseline_comparison = Some(BaselineComparison {
            issues: BTreeMap::from([
                (
                    present_id,
                    BaselineEntry {
                        state: BaselineState::Unchanged,
                        reason: None,
                    },
                ),
                (
                    format!("ri7-{bad_hex}"),
                    BaselineEntry {
                        state: BaselineState::Absent,
                        reason: None,
                    },
                ),
            ]),
        });
        assert!(
            bad_baseline
                .validate()
                .unwrap_err()
                .to_string()
                .contains("valid schema 28 issue ID"),
            "expected baseline ri7-{bad_hex} to fail"
        );
    }
}

#[test]
fn validates_suppression_counts_baseline_comparison_and_observed_limitations() {
    let mut bad_suppression = large_file_report();
    bad_suppression.suppression = SuppressionSummary {
        evidence_count: 2,
        by_rule: BTreeMap::from([("reforge.codebase.large_file".into(), 1)]),
        unused_config_suppressions: Vec::new(),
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
fn coverage_downgrade_detects_capability_and_limitation_regressions_within_partial() {
    let lim = |code: &str, count| CoverageLimitation {
        code: code.into(),
        count,
        message: "limitation".into(),
    };
    let mut baseline = large_file_report();
    let cov = baseline.coverage.get_mut("codebase").unwrap();
    cov.status = CoverageStatus::Partial;
    cov.limitations = vec![lim("unresolved_dependency_edge", 2)];
    cov.languages.insert(
        "rust".into(),
        LanguageCoverage {
            status: CoverageStatus::Partial,
            files: 2,
            functions: 4,
            capabilities: BTreeMap::from([
                (
                    "direct_calls".into(),
                    CapabilityReceipt {
                        status: CoverageStatus::Observed,
                        limitations: Vec::new(),
                    },
                ),
                (
                    "import_graph".into(),
                    CapabilityReceipt {
                        status: CoverageStatus::Partial,
                        limitations: vec![lim("unresolved_import_edge", 1)],
                    },
                ),
            ]),
            limitations: vec![lim("parse_failure", 1)],
        },
    );

    // Same Partial coverage is not a downgrade.
    assert!(baseline.coverage_downgrades(&baseline).is_empty());

    // Capability status drop inside Partial -> Partial.
    let mut cap_drop = baseline.clone();
    cap_drop
        .coverage
        .get_mut("codebase")
        .unwrap()
        .languages
        .get_mut("rust")
        .unwrap()
        .capabilities
        .get_mut("direct_calls")
        .unwrap()
        .status = CoverageStatus::Partial;
    assert_eq!(cap_drop.coverage_downgrades(&baseline), ["codebase"]);

    // Capability limitation increase inside Partial -> Partial.
    let mut cap_lim_growth = baseline.clone();
    cap_lim_growth
        .coverage
        .get_mut("codebase")
        .unwrap()
        .languages
        .get_mut("rust")
        .unwrap()
        .capabilities
        .get_mut("import_graph")
        .unwrap()
        .limitations[0]
        .count = 3;
    assert_eq!(cap_lim_growth.coverage_downgrades(&baseline), ["codebase"]);

    // Top-level unresolved_* count increase inside Partial -> Partial.
    let mut unresolved_growth = baseline.clone();
    unresolved_growth
        .coverage
        .get_mut("codebase")
        .unwrap()
        .limitations[0]
        .count = 5;
    assert_eq!(
        unresolved_growth.coverage_downgrades(&baseline),
        ["codebase"]
    );

    // Language limitation increase inside Partial -> Partial.
    let mut lang_lim_growth = baseline.clone();
    lang_lim_growth
        .coverage
        .get_mut("codebase")
        .unwrap()
        .languages
        .get_mut("rust")
        .unwrap()
        .limitations[0]
        .count = 2;
    assert_eq!(lang_lim_growth.coverage_downgrades(&baseline), ["codebase"]);

    // Decreasing limitations is an improvement, not a downgrade.
    let mut improved = baseline.clone();
    improved.coverage.get_mut("codebase").unwrap().limitations[0].count = 1;
    assert!(improved.coverage_downgrades(&baseline).is_empty());
}

#[test]
fn updated_issue_checks_baseline_rules_and_saturates_limitation_counts() {
    let ev_a = Evidence::new("reforge.codebase.long_function", "fn:a", "long");
    let ev_b = Evidence::new("reforge.codebase.complex_function", "fn:a", "complex");
    let baseline = single_issue_report(vec![ev_a.clone(), ev_b]);
    let mut current = single_issue_report(vec![ev_a]);
    current.coverage.get_mut("codebase").unwrap().rules.insert(
        "reforge.codebase.complex_function".into(),
        RuleExecution {
            status: CoverageStatus::Partial,
            maturity: RuleMaturity::Preview,
            enabled_source: RuleActivation::Enable,
            observations: Vec::new(),
            limitations: vec![CoverageLimitation {
                code: "parse_failure".into(),
                count: 1,
                message: "parse error".into(),
            }],
        },
    );
    current.provenance = default_provenance(&current.coverage, &current.issues);
    let id = baseline.issues[0].id.clone();
    let cmp = current.compare_to(&baseline).unwrap();
    assert_eq!(cmp.issues[&id].state, BaselineState::Unknown);
    assert_eq!(cmp.issues[&id].reason.as_deref(), Some("coverage_changed"));

    // Saturating addition avoids panic/wraparound on extreme limitation counts.
    let mut maxed = large_file_report();
    let cov = maxed.coverage.get_mut("codebase").unwrap();
    cov.status = CoverageStatus::Partial;
    cov.limitations = vec![
        CoverageLimitation {
            code: "unresolved_edge".into(),
            count: usize::MAX,
            message: "a".into(),
        },
        CoverageLimitation {
            code: "unresolved_edge".into(),
            count: 5,
            message: "b".into(),
        },
    ];
    cov.languages.insert(
        "rust".into(),
        LanguageCoverage {
            status: CoverageStatus::Partial,
            files: 1,
            functions: 0,
            capabilities: BTreeMap::new(),
            limitations: vec![CoverageLimitation {
                code: "unresolved_edge".into(),
                count: usize::MAX,
                message: "r".into(),
            }],
        },
    );
    cov.languages.insert(
        "python".into(),
        LanguageCoverage {
            status: CoverageStatus::Partial,
            files: 1,
            functions: 0,
            capabilities: BTreeMap::new(),
            limitations: vec![CoverageLimitation {
                code: "unresolved_edge".into(),
                count: 10,
                message: "p".into(),
            }],
        },
    );
    assert_eq!(
        cov.unresolved_limitation_counts().get("unresolved_edge"),
        Some(&usize::MAX)
    );
    assert!(maxed.coverage_downgrades(&maxed).is_empty());
}

#[test]
fn normalizes_empty_group_symbol_and_rejects_not_applicable_rule_evidence() {
    let group = Subject::Group {
        members: vec![
            EntityRef {
                key: "a".into(),
                path: "src/a.rs".into(),
                symbol: None,
            },
            EntityRef {
                key: "a".into(),
                path: "src/a.rs".into(),
                symbol: Some(String::new()),
            },
        ],
    }
    .canonicalized();
    match group {
        Subject::Group { members } => {
            assert_eq!(members.len(), 1);
            assert_eq!(members[0].symbol, None);
        }
        other => panic!("expected group subject, got {other:?}"),
    }

    let mut not_applicable = large_file_report();
    not_applicable
        .coverage
        .get_mut("codebase")
        .unwrap()
        .rules
        .get_mut("reforge.codebase.large_file")
        .unwrap()
        .status = CoverageStatus::NotApplicable;
    assert!(
        not_applicable
            .validate()
            .unwrap_err()
            .to_string()
            .contains("not_applicable coverage")
    );
    assert!(CoverageStatus::Unsupported < CoverageStatus::NotApplicable);
    assert!(CoverageStatus::NotApplicable < CoverageStatus::Partial);
    assert!(CoverageStatus::Partial < CoverageStatus::Observed);
}

#[path = "validation_tests/coverage_tests.rs"]
mod coverage_tests;
