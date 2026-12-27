use super::*;

#[test]
fn content_fingerprint_tracks_witness_resolution_and_endpoint_languages() {
    let make_issue = |resolution: FlowResolution, src_lang: &str, sink_lang: &str| {
        let mut evidence = Evidence::new(
            "reforge.dataflow.excessive_relay",
            "flow:relay:src:sink",
            "relay",
        );
        evidence.witness = Some(FlowWitness {
            source: FlowEndpoint {
                path: "src/a.rs".into(),
                symbol: "entry".into(),
                language: src_lang.into(),
                line: Some(10),
            },
            sink: FlowEndpoint {
                path: "src/b.rs".into(),
                symbol: "sink".into(),
                language: sink_lang.into(),
                line: Some(20),
            },
            ordered_steps: vec![FlowStep {
                path: "src/a.rs".into(),
                symbol: "entry".into(),
                line: Some(12),
                operation: "call".into(),
                resolution: FlowResolution::Exact,
            }],
            function_hops: 2,
            module_hops: 1,
            resolution,
        });
        Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "dataflow".into(),
            family: "reforge.dataflow.dataflow_ownership".into(),
            subject: Subject::Symbol {
                entity: EntityRef::new("sym:entry", "src/a.rs", Some("entry".into())),
            },
            title: "Relay".into(),
            guidance: "Simplify".into(),
            evidence: vec![evidence],
        })
    };

    let base = make_issue(FlowResolution::Exact, "rust", "rust");
    let diff_res = make_issue(FlowResolution::Modeled, "rust", "rust");
    let diff_src_lang = make_issue(FlowResolution::Exact, "typescript", "rust");
    let diff_sink_lang = make_issue(FlowResolution::Exact, "rust", "python");

    assert_ne!(base.content_fingerprint, diff_res.content_fingerprint);
    assert_ne!(base.content_fingerprint, diff_src_lang.content_fingerprint);
    assert_ne!(base.content_fingerprint, diff_sink_lang.content_fingerprint);
}

#[test]
fn measurements_are_json_numbers() {
    let mut evidence = Evidence::new("reforge.codebase.large_file", "a", "large");
    evidence.measurements.push(Measurement {
        name: "file.loc".into(),
        value: 700.0,
        threshold: Some(600.0),
        unit: "lines".into(),
    });
    let value = serde_json::to_value(report(vec![evidence])).unwrap();
    let measurement = &value["issues"][0]["evidence"][0]["measurements"][0];
    assert!(measurement["value"].is_number());
    assert!(measurement["threshold"].is_number());

    let mut invalid = value;
    invalid["issues"][0]["evidence"][0]["measurements"][0]["value"] = "700".into();
    assert!(serde_json::from_value::<Report>(invalid).is_err());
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
        current
            .compare_to(&different_name)
            .unwrap_err()
            .to_string(),
        "baseline producer does not match the current report"
    );

    let mut different = current.clone();
    different.target.workspace_identity = "rw5-other".into();
    assert_eq!(
        current
            .compare_to(&different)
            .unwrap_err()
            .to_string(),
        "baseline workspace does not match the current report"
    );

    let mut different = current.clone();
    different.coverage.insert(
        "dataflow".into(),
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
                        (
                            "call_return_composition".into(),
                            cap("unresolved_direct_call", 5),
                        ),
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
                "reforge.dataflow.excessive_relay".into(),
                rule("unresolved_flow_edge", 8),
            ),
            (
                "reforge.dataflow.flow_fan_out".into(),
                rule("unresolved_flow_edge", 8),
            ),
        ]),
        limitations: vec![
            lim("unresolved_flow_edge", 8),
            lim("unsupported_language", 2),
        ],
    };
    let counts = cov.unresolved_limitation_counts();
    assert_eq!(counts.get("unresolved_direct_call"), Some(&8));
    assert_eq!(counts.get("unresolved_flow_edge"), Some(&8));
    assert!(!counts.contains_key("unsupported_language"));
    cov.limitations.clear();
    assert_eq!(
        cov.unresolved_limitation_counts()
            .get("unresolved_flow_edge"),
        Some(&8)
    );
}
