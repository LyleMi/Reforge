use super::*;
use reforge_schema::{
    AnalysisCoverage, BaselineComparison, BaselineEntry, BaselineState, CapabilityReceipt,
    CoverageLimitation, CoverageStatus, EntityRef, Evidence, Issue, IssueInput, LanguageCoverage,
    Producer, ReportInput, Subject, SuppressionSummary, Target, default_provenance,
};
use std::collections::BTreeMap;

#[test]
fn infers_extensions() {
    assert_eq!(
        OutputFormat::infer(None, Some(Path::new("report.sarif"))),
        OutputFormat::Sarif
    );
    assert_eq!(
        OutputFormat::infer(None, Some(Path::new("report.yml"))),
        OutputFormat::Yaml
    );
}

#[test]
fn schema_27_is_a_hard_input_boundary() {
    ensure_schema_27(&serde_json::json!({ "schema_version": 27 })).unwrap();
    let error = ensure_schema_27(&serde_json::json!({ "schema_version": 26 }))
        .unwrap_err()
        .to_string();
    assert!(error.contains("expected schema 27"));
}

fn report_with_issue() -> Report {
    let coverage = BTreeMap::from([(
        "codebase".into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 1,
            languages: BTreeMap::from([(
                "rust".into(),
                LanguageCoverage {
                    status: CoverageStatus::Partial,
                    files: 1,
                    functions: 1,
                    capabilities: BTreeMap::from([(
                        "direct_calls".into(),
                        CapabilityReceipt {
                            status: CoverageStatus::Partial,
                            limitations: vec![CoverageLimitation {
                                code: "unresolved_direct_call".into(),
                                count: 1,
                                message: "one call could not be resolved".into(),
                            }],
                        },
                    )]),
                    limitations: Vec::new(),
                },
            )]),
            rules: BTreeMap::new(),
            limitations: Vec::new(),
        },
    )]);
    let issues = vec![Issue::new(IssueInput {
        kind: reforge_schema::IssueKind::Advisory,
        analysis: "codebase".into(),
        family: "reforge.codebase.responsibility_decomposition".into(),
        subject: Subject::File {
            entity: EntityRef::new("file:src/lib.rs", "src/lib.rs", None),
        },
        title: "Large file".into(),
        guidance: "Split it".into(),
        evidence: vec![Evidence::new(
            "reforge.codebase.large_file",
            "file:src/lib.rs",
            "large file",
        )],
    })];
    Report::new(ReportInput {
        producer: Producer {
            name: "reforge.analyze".into(),
            version: "test".into(),
            revision: None,
        },
        target: Target {
            root: "/tmp/work".into(),
            workspace_identity: "rw5-test".into(),
            source_revision: None,
        },
        provenance: default_provenance(&coverage, &issues),
        suppression: SuppressionSummary::default(),
        coverage,
        issues,
    })
}

fn set_single_baseline(report: &mut Report, state: BaselineState, reason: Option<&str>) {
    let issue_id = report.issues[0].id.clone();
    report.baseline_comparison = Some(BaselineComparison {
        issues: BTreeMap::from([(
            issue_id,
            BaselineEntry {
                state,
                reason: reason.map(str::to_owned),
            },
        )]),
    });
}

#[test]
fn sarif_omits_missing_and_unknown_baseline_states() {
    let mut report = report_with_issue();
    let without_baseline = sarif(&report);
    assert!(
        without_baseline["runs"][0]["results"][0]
            .get("baselineState")
            .is_none()
    );

    set_single_baseline(&mut report, BaselineState::Unknown, Some("scope_changed"));
    let unknown = sarif(&report);
    let result = &unknown["runs"][0]["results"][0];
    assert!(result.get("baselineState").is_none());
    assert_eq!(result["properties"]["baselineReason"], "scope_changed");
}

#[test]
fn sarif_emits_only_standard_baseline_state_values() {
    for (state, expected) in [
        (BaselineState::New, "new"),
        (BaselineState::Unchanged, "unchanged"),
        (BaselineState::Updated, "updated"),
        (BaselineState::Absent, "absent"),
    ] {
        let mut report = report_with_issue();
        set_single_baseline(&mut report, state, None);
        assert_eq!(
            sarif(&report)["runs"][0]["results"][0]["baselineState"],
            expected
        );
    }
}

#[test]
fn human_output_includes_language_capability_receipts() {
    let mut output = Vec::new();
    write_report(&mut output, &report_with_issue(), OutputFormat::Human).unwrap();
    let output = String::from_utf8(output).unwrap();

    assert!(output.contains("language rust: Partial (1 files, 1 functions)"));
    assert!(output.contains("capability direct_calls: Partial"));
    assert!(output.contains("unresolved_direct_call (1): one call could not be resolved"));
}

#[test]
fn human_output_summarizes_disabled_rules_without_losing_machine_coverage() {
    let mut report = report_with_issue();
    let rule_exec = |enabled_source| reforge_schema::RuleExecution {
        maturity: "preview".into(),
        enabled_source,
        status: CoverageStatus::Observed,
        observations: Vec::new(),
        limitations: Vec::new(),
    };
    report.coverage.get_mut("codebase").unwrap().rules = BTreeMap::from([
        (
            "reforge.codebase.large_file".into(),
            rule_exec(reforge_schema::RuleActivation::Enable),
        ),
        (
            "reforge.codebase.long_function".into(),
            rule_exec(reforge_schema::RuleActivation::Disabled),
        ),
    ]);
    report.provenance = default_provenance(&report.coverage, &report.issues);

    let mut output = Vec::new();
    write_report(&mut output, &report, OutputFormat::Human).unwrap();
    let output = String::from_utf8(output).unwrap();

    assert!(output.contains("rule reforge.codebase.large_file"));
    assert!(!output.contains("rule reforge.codebase.long_function"));
    assert!(output.contains("1 disabled rule(s) omitted"));

    let json = serde_json::to_value(&report).unwrap();
    assert!(json["coverage"]["codebase"]["rules"]["reforge.codebase.long_function"].is_object());
}

#[test]
fn ensure_schema_27_handles_older_and_newer_versions_without_stale_version_text() {
    let older = ensure_schema_27(&serde_json::json!({ "schema_version": 26 }))
        .unwrap_err()
        .to_string();
    assert!(older.contains("older Reforge report schema 26"));
    assert!(older.contains("expected schema 27"));
    assert!(!older.contains("Reforge 0.2"));

    let newer = ensure_schema_27(&serde_json::json!({ "schema_version": 28 }))
        .unwrap_err()
        .to_string();
    assert!(newer.contains("newer Reforge report schema 28"));
    assert!(newer.contains("expected schema 27"));
    assert!(!newer.contains("Reforge 0.2"));
}

#[test]
fn human_output_renders_locations_measurements_and_witness_summary() {
    let mut evidence = Evidence::new(
        "reforge.dataflow.excessive_relay",
        "flow:relay:src:sink",
        "value relayed across 4 functions",
    );
    evidence.locations.push(reforge_schema::Location {
        path: "src/a.rs".into(),
        line: Some(12),
        symbol: Some("entry".into()),
    });
    evidence.measurements.push(reforge_schema::Measurement {
        name: "flow.function_hops".into(),
        value: 4.0,
        threshold: Some(3.0),
        unit: "hops".into(),
    });
    evidence.witness = Some(reforge_schema::FlowWitness {
        source: reforge_schema::FlowEndpoint {
            path: "src/a.rs".into(),
            symbol: "entry".into(),
            language: "rust".into(),
            line: Some(12),
        },
        sink: reforge_schema::FlowEndpoint {
            path: "src/d.rs".into(),
            symbol: "sink".into(),
            language: "rust".into(),
            line: Some(40),
        },
        ordered_steps: vec![reforge_schema::FlowStep {
            path: "src/b.rs".into(),
            symbol: "relay".into(),
            line: Some(20),
            operation: "argument_to_parameter".into(),
            resolution: reforge_schema::FlowResolution::Exact,
        }],
        function_hops: 4,
        module_hops: 3,
        resolution: reforge_schema::FlowResolution::Exact,
    });
    let coverage = BTreeMap::from([(
        "dataflow".into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 2,
            languages: BTreeMap::new(),
            rules: BTreeMap::new(),
            limitations: Vec::new(),
        },
    )]);
    let issues = vec![Issue::new(IssueInput {
        kind: reforge_schema::IssueKind::Advisory,
        analysis: "dataflow".into(),
        family: "reforge.dataflow.dataflow_ownership".into(),
        subject: Subject::Symbol {
            entity: EntityRef::new("sym:entry", "src/a.rs", Some("entry".into())),
        },
        title: "Excessive relay".into(),
        guidance: "Assign an owner".into(),
        evidence: vec![evidence],
    })];
    let report = Report::new(ReportInput {
        producer: Producer {
            name: "reforge.analyze".into(),
            version: "test".into(),
            revision: None,
        },
        target: Target {
            root: "/tmp/work".into(),
            workspace_identity: "rw5-test".into(),
            source_revision: None,
        },
        provenance: default_provenance(&coverage, &issues),
        suppression: SuppressionSummary::default(),
        coverage,
        issues,
    });

    let mut output = Vec::new();
    write_report(&mut output, &report, OutputFormat::Human).unwrap();
    let output = String::from_utf8(output).unwrap();

    assert!(output.contains("locations: src/a.rs:12 (entry)"));
    assert!(output.contains("measurements: flow.function_hops=4 hops (threshold: 3)"));
    assert!(output.contains("witness: src/a.rs:12::entry (rust) -> src/d.rs:40::sink (rust)"));
    assert!(output.contains("1 steps, 4 function hops, 3 module hops"));
}

#[test]
fn sarif_emits_related_locations_guards_start_line_and_preserves_messages_and_secondary_rules() {
    let mut first = Evidence::new(
        "reforge.codebase.long_function",
        "sym:fn:a",
        "function has 120 lines",
    );
    first.locations.push(reforge_schema::Location {
        path: "src/lib.rs".into(),
        line: Some(0),
        symbol: Some("big_fn".into()),
    });
    first.locations.push(reforge_schema::Location {
        path: "src/helper.rs".into(),
        line: Some(42),
        symbol: Some("helper_fn".into()),
    });
    let mut second = Evidence::new(
        "reforge.codebase.complex_function",
        "sym:fn:a",
        "function has complexity 20",
    );
    second.locations.push(reforge_schema::Location {
        path: "src/lib.rs".into(),
        line: Some(15),
        symbol: Some("big_fn".into()),
    });

    let coverage = BTreeMap::from([(
        "codebase".into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 2,
            languages: BTreeMap::new(),
            rules: BTreeMap::new(),
            limitations: Vec::new(),
        },
    )]);
    let issues = vec![Issue::new(IssueInput {
        kind: reforge_schema::IssueKind::Policy,
        analysis: "codebase".into(),
        family: "reforge.codebase.function_readability".into(),
        subject: Subject::Symbol {
            entity: EntityRef::new("sym:fn:a", "src/lib.rs", Some("big_fn".into())),
        },
        title: "Function readability: big_fn in src/lib.rs".into(),
        guidance: "Reduce the function to named responsibilities.".into(),
        evidence: vec![first, second],
    })];
    let report = Report::new(ReportInput {
        producer: Producer {
            name: "reforge.analyze".into(),
            version: "test".into(),
            revision: None,
        },
        target: Target {
            root: "/tmp/work".into(),
            workspace_identity: "rw5-test".into(),
            source_revision: None,
        },
        provenance: default_provenance(&coverage, &issues),
        suppression: SuppressionSummary::default(),
        coverage,
        issues,
    });

    let out = sarif(&report);
    let result = &out["runs"][0]["results"][0];
    assert!(result["locations"][0]["physicalLocation"]["region"]["startLine"].as_u64().unwrap() >= 1);
    let related = result["relatedLocations"].as_array().unwrap();
    assert_eq!(related.len(), 2);
    assert_eq!(related[0]["id"], 1);
    assert_eq!(related[1]["id"], 2);
    let message = result["message"]["text"].as_str().unwrap();
    assert!(message.contains("function has 120 lines"), "{message}");
    assert!(message.contains("function has complexity 20"), "{message}");
    assert!(
        message.contains("Reduce the function to named responsibilities."),
        "{message}"
    );
    let secondary = result["properties"]["secondaryRules"].as_array().unwrap();
    assert_eq!(secondary.len(), 1);
}
