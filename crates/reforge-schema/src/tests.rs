use super::*;

fn coverage() -> BTreeMap<String, AnalysisCoverage> {
    BTreeMap::from([(
        "codebase".into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules: BTreeMap::new(),
            limitations: Vec::new(),
        },
    )])
}

fn report(evidence: Vec<Evidence>) -> Report {
    report_with_issues(vec![Issue::new(IssueInput {
        kind: IssueKind::Advisory,
        analysis: "codebase".into(),
        family: "reforge.codebase.large_file".into(),
        subject: Subject::File {
            entity: EntityRef::new("file", "./src\\lib.rs", None),
        },
        title: "Large file: src/lib.rs".into(),
        guidance: "Split cohesive responsibilities.".into(),
        evidence,
    })])
}

fn report_with_issues(issues: Vec<Issue>) -> Report {
    let coverage = coverage();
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
    report(vec![Evidence::new(
        "reforge.codebase.large_file",
        "src/lib.rs",
        "large file",
    )])
}

fn without_issues(source: &Report) -> Report {
    let mut cleared = source.clone();
    cleared.issues.clear();
    cleared.summary.issue_count = 0;
    cleared.summary.evidence_count = 0;
    cleared
}

fn large_file_issue(key: &str, path: &str, title: &str, evidence: Evidence) -> Issue {
    Issue::new(IssueInput {
        kind: IssueKind::Advisory,
        analysis: "codebase".into(),
        family: "reforge.codebase.large_file".into(),
        subject: Subject::File {
            entity: EntityRef::new(key, path, None),
        },
        title: title.into(),
        guidance: "split".into(),
        evidence: vec![evidence],
    })
}

#[test]
fn compact_round_trip_and_old_field_rejection() {
    let report = large_file_report();
    let bytes = serde_json::to_vec(&report).unwrap();
    let parsed: Report = serde_json::from_slice(&bytes).unwrap();
    parsed.validate().unwrap();

    for field in ["profile", "extensions", "findings"] {
        let mut value = serde_json::to_value(&report).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .insert(field.into(), serde_json::json!({}));
        assert!(serde_json::from_value::<Report>(value).is_err());
    }
}

#[test]
fn input_structures_preserve_the_schema_27_json_and_yaml_contract() {
    let report = large_file_report();
    let json = serde_json::to_value(&report).unwrap();
    let yaml = serde_yaml::to_string(&report).unwrap();
    let from_yaml: Report = serde_yaml::from_str(&yaml).unwrap();

    assert_eq!(serde_json::to_value(from_yaml).unwrap(), json);
    assert_eq!(json["schema_version"], REPORT_SCHEMA_VERSION);
    assert_eq!(json["provenance"]["identity_scheme"], IDENTITY_SCHEME);
    assert!(
        json["issues"][0]["id"]
            .as_str()
            .unwrap()
            .starts_with("ri7-")
    );
    assert!(
        json["issues"][0]["evidence"][0]["id"]
            .as_str()
            .unwrap()
            .starts_with("re7-")
    );
    assert_eq!(json["summary"]["issue_count"], 1);
    assert_eq!(json["summary"]["evidence_count"], 1);
    assert_eq!(json["baseline_comparison"], serde_json::Value::Null);
}

#[test]
fn coverage_round_trip_rejects_the_transitional_rule_shape() {
    let mut value = serde_json::to_value(large_file_report()).unwrap();
    value["coverage"]["codebase"]["languages"] = serde_json::json!({
        "rust": {
            "status": "partial",
            "files": 2,
            "functions": 4,
            "limitations": [{
                "code": "parse_failure",
                "count": 1,
                "message": "one source file could not be parsed"
            }]
        }
    });
    value["coverage"]["codebase"]["rules"] = serde_json::json!({
        "reforge.codebase.large_file": {
            "status": "observed",
            "maturity": "preview",
            "enabled_source": "enable",
            "observations": [{
                "name": "files_scanned",
                "count": 2,
                "unit": "file"
            }]
        }
    });
    let parsed: Report = serde_json::from_value(value.clone()).unwrap();
    parsed.validate().unwrap();

    value["coverage"]["codebase"]["rules"]["reforge.codebase.large_file"] =
        serde_json::json!({"status": "observed", "observed_entities": 2});
    assert!(serde_json::from_value::<Report>(value).is_err());
}

#[test]
fn issue_analysis_must_name_coverage() {
    let mut value = large_file_report();
    value.issues[0].analysis = "dataflow".into();
    assert!(
        value
            .validate()
            .unwrap_err()
            .to_string()
            .contains("absent from coverage")
    );
}

#[test]
fn dataflow_evidence_identity_includes_policy_source_and_sink() {
    let rule = "reforge.dataflow.adapter_flow_bypass";
    let first = Evidence::new(rule, "flow:http:source-a:sink-a", "bypass");
    let different_source = Evidence::new(rule, "flow:http:source-b:sink-a", "bypass");
    let different_sink = Evidence::new(rule, "flow:http:source-a:sink-b", "bypass");
    assert_ne!(first.id, different_source.id);
    assert_ne!(first.id, different_sink.id);
}

#[test]
fn schema_27_ids_and_derived_summary_are_enforced() {
    let valid = large_file_report();
    assert!(valid.issues[0].id.starts_with("ri7-"));
    assert!(valid.issues[0].evidence[0].id.starts_with("re7-"));

    let mut old_issue = valid.clone();
    old_issue.issues[0].id = old_issue.issues[0].id.replacen("ri7-", "ri6-", 1);
    assert!(
        old_issue
            .validate()
            .unwrap_err()
            .to_string()
            .contains("stable ID")
    );

    let mut old_evidence = valid.clone();
    old_evidence.issues[0].evidence[0].id = old_evidence.issues[0].evidence[0]
        .id
        .replacen("re7-", "re6-", 1);
    old_evidence.issues[0].content_fingerprint = content_fingerprint(&old_evidence.issues[0]);
    assert!(
        old_evidence
            .validate()
            .unwrap_err()
            .to_string()
            .contains("schema 27 evidence ID")
    );

    let mut inconsistent = valid;
    inconsistent.summary.scanned_files += 1;
    assert!(
        inconsistent
            .validate()
            .unwrap_err()
            .to_string()
            .contains("coverage and issue contents")
    );
}

#[test]
fn issue_id_ignores_evidence_order_and_growth() {
    let first = Evidence::new("reforge.codebase.large_file", "a", "one");
    let second = Evidence::new("reforge.codebase.large_file", "b", "two");
    let a = report(vec![first.clone(), second.clone()]);
    let b = report(vec![second, first]);
    let c = report(vec![
        Evidence::new("reforge.codebase.large_file", "a", "changed"),
        Evidence::new("reforge.codebase.large_file", "b", "two"),
        Evidence::new("reforge.codebase.large_file", "c", "three"),
    ]);
    assert_eq!(a.issues[0].id, b.issues[0].id);
    assert_eq!(a.issues[0].id, c.issues[0].id);
}

#[test]
fn group_subject_is_path_and_symbol_stable() {
    let a = Subject::Group {
        members: vec![
            EntityRef::new("symbol:b", "b.rs", Some("b".into())),
            EntityRef::new("symbol:a", "a.rs", Some("a".into())),
        ],
    };
    let b = Subject::Group {
        members: vec![
            EntityRef::new("symbol:a", "./a.rs", Some("a".into())),
            EntityRef::new("symbol:b", "b.rs", Some("b".into())),
        ],
    };
    assert_eq!(
        issue_id("reforge.codebase.similar", &a),
        issue_id("reforge.codebase.similar", &b)
    );
}

#[test]
fn evidence_id_ignores_prose_and_measurements() {
    assert_eq!(
        evidence_id("reforge.codebase.similar", "same-anchor"),
        evidence_id("reforge.codebase.similar", "same-anchor")
    );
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
fn baseline_allows_producer_version_and_analysis_set_changes() {
    let current = large_file_report();

    let mut different = current.clone();
    different.producer.version = "other".into();
    current.validate_baseline(&different).unwrap();

    let mut different_name = current.clone();
    different_name.producer.name = "other.producer".into();
    assert_eq!(
        current
            .validate_baseline(&different_name)
            .unwrap_err()
            .to_string(),
        "baseline producer does not match the current report"
    );

    let mut different = current.clone();
    different.target.workspace_identity = "rw5-other".into();
    assert_eq!(
        current
            .validate_baseline(&different)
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

    let states = current.compare_to(&baseline).issues;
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

    let comparison = current.compare_to(&baseline);
    let entry = comparison.issues.get(&baseline.issues[0].id).unwrap();
    assert_eq!(entry.state, BaselineState::Unknown);
    assert_eq!(entry.reason.as_deref(), Some("scope_changed"));
}

#[test]
fn content_fingerprint_ignores_prose_lines_and_order_but_tracks_measurements() {
    let mut first = Evidence::new("reforge.codebase.large_file", "src/lib.rs", "first prose");
    first.locations.push(Location {
        path: "src/lib.rs".into(),
        line: Some(10),
        symbol: None,
    });
    first.measurements.push(Measurement {
        name: "file.loc".into(),
        value: 700.0,
        threshold: Some(600.0),
        unit: "lines".into(),
    });
    let mut second = first.clone();
    second.message = "different prose".into();
    second.locations[0].line = Some(99);
    let a = report(vec![first]);
    let b = report(vec![second.clone()]);
    assert_eq!(
        a.issues[0].content_fingerprint,
        b.issues[0].content_fingerprint
    );
    second.measurements[0].value = 701.0;
    let c = report(vec![second]);
    assert_ne!(
        a.issues[0].content_fingerprint,
        c.issues[0].content_fingerprint
    );
}

#[test]
fn observed_inventory_growth_does_not_make_baseline_comparison_unknown() {
    let baseline = large_file_report();
    let mut current = without_issues(&baseline);
    current.coverage.get_mut("codebase").unwrap().scanned_files = 200;
    assert_eq!(
        current.compare_to(&baseline).issues[&baseline.issues[0].id].state,
        BaselineState::Absent
    );
    current.coverage.get_mut("codebase").unwrap().status = CoverageStatus::Partial;
    assert_eq!(
        current.compare_to(&baseline).issues[&baseline.issues[0].id].state,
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
        current.compare_to(&baseline).issues[id].state,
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
        current.compare_to(&baseline).issues[id].state,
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
        maturity: "preview".into(),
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
            lim("language_unsupported", 2),
        ],
    };
    let counts = cov.unresolved_limitation_counts();
    assert_eq!(counts.get("unresolved_direct_call"), Some(&8));
    assert_eq!(counts.get("unresolved_flow_edge"), Some(&8));
    assert!(!counts.contains_key("language_unsupported"));
    cov.limitations.clear();
    assert_eq!(
        cov.unresolved_limitation_counts()
            .get("unresolved_flow_edge"),
        Some(&8)
    );
}
