use std::collections::BTreeMap;

use super::*;

fn observed_rule() -> RuleExecution {
    RuleExecution {
        status: CoverageStatus::Observed,
        maturity: RuleMaturity::Stable,
        enabled_source: RuleActivation::Enable,
        observations: Vec::new(),
        limitations: Vec::new(),
    }
}

fn coverage_for_issues(issues: &[Issue]) -> BTreeMap<String, AnalysisCoverage> {
    let mut rules = BTreeMap::from([("reforge.codebase.large_file".into(), observed_rule())]);
    for issue in issues {
        for evidence in &issue.evidence {
            rules
                .entry(evidence.rule.clone())
                .or_insert_with(observed_rule);
        }
    }
    BTreeMap::from([(
        "codebase".into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules,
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
    let coverage = coverage_for_issues(&issues);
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

    let mut with_witness = serde_json::to_value(&report).unwrap();
    with_witness["issues"][0]["evidence"][0]
        .as_object_mut()
        .unwrap()
        .insert("witness".into(), serde_json::json!({}));
    assert!(serde_json::from_value::<Report>(with_witness).is_err());
}

#[test]
fn input_structures_preserve_the_schema_28_json_contract() {
    let report = large_file_report();
    let json = serde_json::to_value(&report).unwrap();
    let text = serde_json::to_string(&report).unwrap();
    let loaded = load_report_str(&text).unwrap();

    assert_eq!(loaded, report);
    assert_eq!(json["schema_version"], 28);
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
    assert_eq!(
        json["coverage"]["codebase"]["rules"]["reforge.codebase.large_file"]["maturity"],
        "stable"
    );
    assert!(
        json["suppression"]
            .get("unused_config_suppressions")
            .is_none()
    );
}

#[test]
fn rule_maturity_serializes_lowercase_and_rejects_unknown_values() {
    assert_eq!(
        serde_json::to_string(&RuleMaturity::Stable).unwrap(),
        "\"stable\""
    );
    assert_eq!(
        serde_json::to_string(&RuleMaturity::Preview).unwrap(),
        "\"preview\""
    );
    assert_eq!(RuleMaturity::Stable.to_string(), "stable");
    assert_eq!(RuleMaturity::Preview.to_string(), "preview");
    assert_eq!(
        serde_json::from_str::<RuleMaturity>("\"stable\"").unwrap(),
        RuleMaturity::Stable
    );
    assert_eq!(
        serde_json::from_str::<RuleMaturity>("\"preview\"").unwrap(),
        RuleMaturity::Preview
    );
    assert!(serde_json::from_str::<RuleMaturity>("\"experimental\"").is_err());
}

#[test]
fn unused_config_suppressions_round_trips_and_validates() {
    let mut report = large_file_report();
    report.suppression.unused_config_suppressions =
        vec!["reforge.codebase.long_function: src/legacy.rs".into()];
    report.validate().unwrap();

    let json = serde_json::to_string(&report).unwrap();
    let parsed = load_report_str(&json).unwrap();
    assert_eq!(
        parsed.suppression.unused_config_suppressions,
        vec!["reforge.codebase.long_function: src/legacy.rs"]
    );

    report
        .suppression
        .unused_config_suppressions
        .push("   ".into());
    assert!(
        report
            .validate()
            .unwrap_err()
            .to_string()
            .contains("unused_config_suppressions")
    );
}

#[test]
fn load_report_str_and_file_enforce_schema_version_boundaries() {
    let valid = large_file_report();
    let json = serde_json::to_string(&valid).unwrap();
    assert_eq!(load_report_str(&format!("\u{feff}{json}")).unwrap(), valid);

    let older_err = load_report_str(r#"{"schema_version": 27, "legacy": true}"#)
        .unwrap_err()
        .to_string();
    assert!(
        older_err.contains("older Reforge report schema 27"),
        "{older_err}"
    );
    assert!(
        older_err.contains(&format!("expected schema {REPORT_SCHEMA_VERSION}")),
        "{older_err}"
    );

    let newer_err = load_report_str(r#"{"schema_version": 29, "future_field": 1}"#)
        .unwrap_err()
        .to_string();
    assert!(
        newer_err.contains("newer Reforge report schema 29"),
        "{newer_err}"
    );
    assert!(
        newer_err.contains(&format!("expected schema {REPORT_SCHEMA_VERSION}")),
        "{newer_err}"
    );

    let missing_err = load_report_str(r#"{"issues": []}"#)
        .unwrap_err()
        .to_string();
    assert!(
        missing_err.contains("missing schema_version"),
        "{missing_err}"
    );

    let mut path = std::env::temp_dir();
    path.push(format!("reforge-schema-test-{}.json", std::process::id()));
    std::fs::write(&path, &json).unwrap();
    let loaded = load_report(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    assert_eq!(loaded, valid);
}

#[test]
fn producer_neutral_analyses_validate_with_safe_dotted_identifiers() {
    let rule = "acme.security.sql_injection";
    let analysis = "acme.security";
    let coverage = BTreeMap::from([(
        analysis.into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules: BTreeMap::from([(rule.into(), observed_rule())]),
            limitations: Vec::new(),
        },
    )]);
    let issues = vec![Issue::new(IssueInput {
        kind: IssueKind::Policy,
        analysis: analysis.into(),
        family: "acme.security.injection".into(),
        subject: Subject::File {
            entity: EntityRef::new("file", "src/db.rs", None),
        },
        title: "SQL injection".into(),
        guidance: "Use parameterized queries.".into(),
        evidence: vec![Evidence::new(rule, "src/db.rs:10", "unsanitized query")],
    })];
    let report = Report::new(ReportInput {
        producer: Producer {
            name: "acme.lint".into(),
            version: "1.0.0".into(),
            revision: None,
        },
        target: Target {
            root: "/tmp/repo".into(),
            workspace_identity: "rw5-acme".into(),
            source_revision: None,
        },
        provenance: default_provenance(&coverage, &issues),
        suppression: SuppressionSummary::default(),
        coverage,
        issues,
    });
    report.validate().unwrap();

    for bad_analysis in ["", ".bad", "bad.", "bad..name", "bad/name", "BAD"] {
        let mut invalid = report.clone();
        let cov = invalid.coverage.remove(analysis).unwrap();
        let prov = invalid.provenance.analyses.remove(analysis).unwrap();
        invalid.coverage.insert(bad_analysis.into(), cov);
        invalid
            .provenance
            .analyses
            .insert(bad_analysis.into(), prov);
        invalid.issues[0].analysis = bad_analysis.into();
        invalid.issues[0].content_fingerprint = content_fingerprint(&invalid.issues[0]);
        assert!(
            invalid.validate().is_err(),
            "expected `{bad_analysis}` to be rejected"
        );
    }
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
    value.issues[0].analysis = "acme.security".into();
    assert!(
        value
            .validate()
            .unwrap_err()
            .to_string()
            .contains("absent from coverage")
    );
}

#[test]
fn schema_28_ids_and_derived_summary_are_enforced() {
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
            .contains("valid schema 28 issue ID")
    );

    let mut wrong_issue_hash = valid.clone();
    wrong_issue_hash.issues[0].id = "ri7-0123456789abcdef0123".into();
    assert!(
        wrong_issue_hash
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
            .contains("valid schema 28 evidence ID")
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
    let mut first = Evidence::new(
        "reforge.codebase.long_function",
        "same-anchor",
        "first prose message",
    );
    first.measurements.push(Measurement {
        name: "function.loc".into(),
        value: 100.0,
        threshold: Some(80.0),
        comparison: Some(ThresholdComparison::Gt),
        unit: "lines".into(),
    });
    let second = Evidence::new(
        "reforge.codebase.long_function",
        "same-anchor",
        "completely different prose",
    );
    assert_eq!(first.id, second.id);
    assert_ne!(first.message, second.message);
}

#[path = "tests/contract_tests.rs"]
mod contract_tests;
