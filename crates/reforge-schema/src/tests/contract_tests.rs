use super::*;

#[test]
fn measurements_are_json_numbers() {
    let mut evidence = Evidence::new("reforge.codebase.large_file", "a", "large");
    evidence.measurements.push(Measurement {
        name: "file.loc".into(),
        value: 700.0,
        threshold: Some(600.0),
        comparison: Some(ThresholdComparison::Gt),
        unit: "lines".into(),
    });
    let value = serde_json::to_value(report(vec![evidence])).unwrap();
    let measurement = &value["issues"][0]["evidence"][0]["measurements"][0];
    assert!(measurement["value"].is_number());
    assert!(measurement["threshold"].is_number());
    assert_eq!(measurement["comparison"], "gt");

    let mut invalid = value;
    invalid["issues"][0]["evidence"][0]["measurements"][0]["value"] = "700".into();
    assert!(serde_json::from_value::<Report>(invalid).is_err());
}

#[test]
fn measurement_comparison_serializes_and_round_trips() {
    for (comparison, expected) in [
        (ThresholdComparison::Gt, "gt"),
        (ThresholdComparison::Gte, "gte"),
        (ThresholdComparison::Lt, "lt"),
    ] {
        let mut evidence = Evidence::new("reforge.codebase.large_file", "a", "large");
        evidence.measurements.push(Measurement {
            name: "file.loc".into(),
            value: 700.0,
            threshold: Some(600.0),
            comparison: Some(comparison),
            unit: "lines".into(),
        });
        let rep = report(vec![evidence]);
        let value = serde_json::to_value(&rep).unwrap();
        assert_eq!(
            value["issues"][0]["evidence"][0]["measurements"][0]["comparison"],
            expected
        );
        let parsed: Report = serde_json::from_value(value).unwrap();
        parsed.validate().unwrap();
        assert_eq!(
            parsed.issues[0].evidence[0].measurements[0].comparison,
            Some(comparison)
        );
    }

    let mut without_comparison = Evidence::new("reforge.codebase.large_file", "a", "large");
    without_comparison.measurements.push(Measurement {
        name: "file.loc".into(),
        value: 700.0,
        threshold: None,
        comparison: None,
        unit: "lines".into(),
    });
    let rep = report(vec![without_comparison]);
    let value = serde_json::to_value(&rep).unwrap();
    assert!(
        value["issues"][0]["evidence"][0]["measurements"][0]
            .get("comparison")
            .is_none()
    );
    let parsed: Report = serde_json::from_value(value).unwrap();
    parsed.validate().unwrap();
    assert_eq!(
        parsed.issues[0].evidence[0].measurements[0].comparison,
        None
    );

    assert!(serde_json::from_str::<ThresholdComparison>("\"lte\"").is_err());
}

#[test]
fn baseline_allows_producer_version_and_analysis_set_changes_and_compare_to_validates() {
    let current = large_file_report();

    let mut different = current.clone();
    different.producer.version = "other".into();
    current.validate_baseline(&different).unwrap();
    current.compare_to(&different).unwrap();

    let mut different_name = current.clone();
    different_name.producer.name = "other.producer".into();
    assert_eq!(
        current
            .validate_baseline(&different_name)
            .unwrap_err()
            .to_string(),
        "baseline producer does not match the current report"
    );
    assert_eq!(
        current.compare_to(&different_name).unwrap_err().to_string(),
        "baseline producer does not match the current report"
    );

    let mut different = current.clone();
    different.target.workspace_identity = "rw5-other".into();
    assert_eq!(
        current.compare_to(&different).unwrap_err().to_string(),
        "baseline workspace does not match the current report"
    );

    let mut different = current.clone();
    different.coverage.insert(
        "acme.security".into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules: BTreeMap::new(),
            limitations: Vec::new(),
        },
    );
    current.validate_baseline(&different).unwrap();
    current.compare_to(&different).unwrap();
}

#[test]
fn coverage_downgrade_does_not_resolve_disappearing_issues() {
    let baseline = large_file_report();
    let mut current = without_issues(&baseline);
    current.coverage.get_mut("codebase").unwrap().status = CoverageStatus::Partial;

    assert_eq!(current.coverage_downgrades(&baseline), ["codebase"]);
    assert_eq!(
        current
            .compare_to(&baseline)
            .unwrap()
            .issues
            .get(&baseline.issues[0].id)
            .unwrap()
            .state,
        BaselineState::Unknown
    );
}

#[test]
fn baseline_matrix_distinguishes_updated_new_absent_and_unchanged() {
    let unchanged = Evidence::new("reforge.codebase.large_file", "src/a.rs", "same");
    let mut updated = Evidence::new("reforge.codebase.large_file", "src/b.rs", "before");
    updated.measurements.push(Measurement {
        name: "file.loc".into(),
        value: 700.0,
        threshold: Some(600.0),
        comparison: Some(ThresholdComparison::Gt),
        unit: "lines".into(),
    });
    let absent = Evidence::new("reforge.codebase.large_file", "src/c.rs", "absent");
    let baseline = report_with_issues(vec![
        large_file_issue(
            "file",
            "./src\\lib.rs",
            "Large file: src/lib.rs",
            unchanged.clone(),
        ),
        large_file_issue("file:b", "src/b.rs", "B", updated.clone()),
        large_file_issue("file:c", "src/c.rs", "C", absent),
    ]);

    updated.measurements[0].value = 701.0;
    let new = Evidence::new("reforge.codebase.large_file", "src/d.rs", "new");
    let current = report_with_issues(vec![
        large_file_issue("file", "./src\\lib.rs", "Large file: src/lib.rs", unchanged),
        large_file_issue("file:b", "src/b.rs", "B changed prose", updated),
        large_file_issue("file:d", "src/d.rs", "D", new),
    ]);

    let states = current.compare_to(&baseline).unwrap().issues;
    assert!(
        states
            .values()
            .any(|entry| entry.state == BaselineState::Unchanged)
    );
    assert!(
        states
            .values()
            .any(|entry| entry.state == BaselineState::Updated)
    );
    assert!(
        states
            .values()
            .any(|entry| entry.state == BaselineState::New)
    );
    assert!(
        states
            .values()
            .any(|entry| entry.state == BaselineState::Absent)
    );
}

#[test]
fn scope_change_keeps_disappearing_issues_unknown() {
    let baseline = large_file_report();
    let mut current = without_issues(&baseline);
    current.provenance.scope_digest = "different-scope".into();

    let comparison = current.compare_to(&baseline).unwrap();
    let entry = comparison.issues.get(&baseline.issues[0].id).unwrap();
    assert_eq!(entry.state, BaselineState::Unknown);
    assert_eq!(entry.reason.as_deref(), Some("scope_changed"));
}

#[test]
fn observed_inventory_growth_does_not_make_baseline_comparison_unknown() {
    let baseline = large_file_report();
    let mut current = without_issues(&baseline);
    current.coverage.get_mut("codebase").unwrap().scanned_files = 200;
    assert_eq!(
        current.compare_to(&baseline).unwrap().issues[&baseline.issues[0].id].state,
        BaselineState::Absent
    );
    current.coverage.get_mut("codebase").unwrap().status = CoverageStatus::Partial;
    assert_eq!(
        current.compare_to(&baseline).unwrap().issues[&baseline.issues[0].id].state,
        BaselineState::Unknown
    );
}

#[test]
fn present_baseline_issues_are_unknown_when_scope_or_rule_semantics_change() {
    let baseline = large_file_report();
    let id = &baseline.issues[0].id;
    let mut current = baseline.clone();
    current.provenance.scope_digest = "changed".into();
    assert_eq!(
        current.compare_to(&baseline).unwrap().issues[id].state,
        BaselineState::Unknown
    );
    let mut current = baseline.clone();
    current
        .provenance
        .rules
        .get_mut("reforge.codebase.large_file")
        .unwrap()
        .semantic_version = "2.0.0".into();
    assert_eq!(
        current.compare_to(&baseline).unwrap().issues[id].state,
        BaselineState::Unknown
    );
}

#[test]
fn unresolved_limitation_counts_deduplicates_shared_rules_and_sums_languages() {
    let lim = |code: &str, count| CoverageLimitation {
        code: code.into(),
        count,
        message: "unresolved".into(),
    };
    let cap = |code: &str, count| CapabilityReceipt {
        status: CoverageStatus::Partial,
        limitations: vec![lim(code, count)],
    };
    let lang = |functions, capabilities| LanguageCoverage {
        status: CoverageStatus::Observed,
        files: 1,
        functions,
        capabilities,
        limitations: Vec::new(),
    };
    let rule = |code: &str, count| RuleExecution {
        status: CoverageStatus::Partial,
        maturity: RuleMaturity::Preview,
        enabled_source: RuleActivation::Enable,
        observations: Vec::new(),
        limitations: vec![lim(code, count)],
    };
    let mut cov = AnalysisCoverage {
        status: CoverageStatus::Partial,
        scanned_files: 2,
        languages: BTreeMap::from([
            (
                "rust".into(),
                lang(
                    2,
                    BTreeMap::from([
                        ("direct_calls".into(), cap("unresolved_direct_call", 5)),
                        ("symbol_resolution".into(), cap("unresolved_direct_call", 5)),
                    ]),
                ),
            ),
            (
                "python".into(),
                lang(
                    1,
                    BTreeMap::from([("direct_calls".into(), cap("unresolved_direct_call", 3))]),
                ),
            ),
        ]),
        rules: BTreeMap::from([
            (
                "reforge.codebase.dependency_cycle".into(),
                rule("unresolved_dependency_edge", 8),
            ),
            (
                "reforge.codebase.dependency_hub".into(),
                rule("unresolved_dependency_edge", 8),
            ),
        ]),
        limitations: vec![
            lim("unresolved_dependency_edge", 8),
            lim("unsupported_language", 2),
        ],
    };
    let counts = cov.unresolved_limitation_counts();
    assert_eq!(counts.get("unresolved_direct_call"), Some(&8));
    assert_eq!(counts.get("unresolved_dependency_edge"), Some(&8));
    assert!(!counts.contains_key("unsupported_language"));
    cov.limitations.clear();
    assert_eq!(
        cov.unresolved_limitation_counts()
            .get("unresolved_dependency_edge"),
        Some(&8)
    );

    // Disabled rules carrying unresolved_* limitations must not pollute unresolved counts.
    cov.rules.insert(
        "reforge.codebase.disabled_dep".into(),
        RuleExecution {
            status: CoverageStatus::Partial,
            maturity: RuleMaturity::Stable,
            enabled_source: RuleActivation::Disabled,
            observations: Vec::new(),
            limitations: vec![lim("unresolved_disabled_edge", 99)],
        },
    );
    assert!(
        !cov.unresolved_limitation_counts()
            .contains_key("unresolved_disabled_edge")
    );
}
