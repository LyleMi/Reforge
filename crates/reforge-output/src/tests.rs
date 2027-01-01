use std::collections::{BTreeMap, BTreeSet};

use reforge_schema::{
    AnalysisCoverage, AnalysisProvenance, BaselineComparison, BaselineEntry, BaselineState,
    CapabilityReceipt, CoverageLimitation, CoverageStatus, EntityRef, Evidence, IDENTITY_SCHEME,
    Issue, IssueInput, IssueKind, LanguageCoverage, Location, Measurement, Producer,
    REPORT_SCHEMA_VERSION, ReportInput, ReportProvenance, RuleActivation, RuleExecution,
    RuleMaturity, RuleProvenance, Subject, SuppressionSummary, Target, ThresholdComparison,
};

use super::*;

fn test_provenance(
    coverage: &BTreeMap<String, AnalysisCoverage>,
    issues: &[Issue],
) -> ReportProvenance {
    let analyses = coverage
        .keys()
        .map(|analysis| {
            (
                analysis.clone(),
                AnalysisProvenance {
                    config_digest: format!("cfg-{analysis}"),
                    policy_digest: format!("pol-{analysis}"),
                },
            )
        })
        .collect();
    let rules = coverage
        .values()
        .flat_map(|analysis| analysis.rules.keys().map(String::as_str))
        .chain(
            issues
                .iter()
                .flat_map(|issue| issue.evidence.iter().map(|evidence| evidence.rule.as_str())),
        )
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|rule| {
            (
                rule.to_owned(),
                RuleProvenance {
                    semantic_version: "1.0.0".into(),
                    evaluation_digest: format!("eval-{rule}"),
                },
            )
        })
        .collect();
    ReportProvenance {
        identity_scheme: IDENTITY_SCHEME.into(),
        scope_digest: "scope-test".into(),
        analyses,
        rules,
    }
}

fn active_rule(maturity: RuleMaturity) -> RuleExecution {
    RuleExecution {
        status: CoverageStatus::Observed,
        maturity,
        enabled_source: RuleActivation::Enable,
        observations: Vec::new(),
        limitations: Vec::new(),
    }
}

#[test]
fn infers_extensions_without_yaml() {
    assert_eq!(
        OutputFormat::infer(None, Some(Path::new("report.sarif"))),
        OutputFormat::Sarif
    );
    assert_eq!(
        OutputFormat::infer(None, Some(Path::new("report.sarif.json"))),
        OutputFormat::Sarif
    );
    assert_eq!(
        OutputFormat::infer(None, Some(Path::new("REPORT.SARIF.JSON"))),
        OutputFormat::Sarif
    );
    assert_eq!(
        OutputFormat::infer(None, Some(Path::new("report.json"))),
        OutputFormat::Json
    );
    assert_eq!(
        OutputFormat::infer(None, Some(Path::new("report.yml"))),
        OutputFormat::Human
    );
}

#[test]
fn write_report_json_round_trips_and_sarif_hardens_unknown_reasons_and_active_rules() {
    let mut report = report_with_issue();
    let mut out = Vec::new();
    write_report(&mut out, &report, OutputFormat::Json).unwrap();
    let json = String::from_utf8(out).unwrap();
    assert_eq!(reforge_schema::load_report_str(&json).unwrap(), report);
    assert_eq!(report.schema_version, REPORT_SCHEMA_VERSION);

    // Blank/missing unknown baseline reasons normalize to `"baseline_state_unknown"` in SARIF.
    let present_id = report.issues[0].id.clone();
    let missing_id = "ri7-fedcba9876543210fedc".to_owned();
    report.baseline_comparison = Some(BaselineComparison {
        issues: BTreeMap::from([
            (
                present_id,
                BaselineEntry {
                    state: BaselineState::Unknown,
                    reason: Some("   ".into()),
                },
            ),
            (
                missing_id.clone(),
                BaselineEntry {
                    state: BaselineState::Unknown,
                    reason: None,
                },
            ),
        ]),
    });
    // Inactive provenance rule (not active in coverage) is omitted from SARIF driver rules.
    report.provenance.rules.insert(
        "reforge.codebase.inactive_rule".into(),
        RuleProvenance {
            semantic_version: "0.0.0".into(),
            evaluation_digest: "eval7-inactive".into(),
        },
    );
    let sarif_doc = sarif(&report);
    let run = &sarif_doc["runs"][0];
    let driver_ids: Vec<&str> = run["tool"]["driver"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(!driver_ids.contains(&"reforge.codebase.inactive_rule"));
    assert_eq!(
        run["results"][0]["properties"]["baselineReason"],
        "baseline_state_unknown"
    );
    assert_eq!(
        run["properties"]["unknownBaselineIssues"][0]["id"],
        missing_id
    );
    assert_eq!(
        run["properties"]["unknownBaselineIssues"][0]["reason"],
        "baseline_state_unknown"
    );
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
            rules: BTreeMap::from([(
                "reforge.codebase.large_file".into(),
                active_rule(RuleMaturity::Stable),
            )]),
            limitations: Vec::new(),
        },
    )]);
    let issues = vec![Issue::new(IssueInput {
        kind: IssueKind::Advisory,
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
        provenance: test_provenance(&coverage, &issues),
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
    let first_result = &without_baseline["runs"][0]["results"][0];
    assert!(first_result.get("baselineState").is_none());

    set_single_baseline(&mut report, BaselineState::Unknown, Some("scope_changed"));
    let unknown = sarif(&report);
    let result = &unknown["runs"][0]["results"][0];
    assert!(result.get("baselineState").is_none());
    assert_eq!(result["properties"]["baselineState"], "unknown");
    assert_eq!(result["properties"]["baselineReason"], "scope_changed");
}

#[test]
fn sarif_emits_only_standard_baseline_state_values() {
    for (state, expected) in [
        (BaselineState::New, "new"),
        (BaselineState::Unchanged, "unchanged"),
        (BaselineState::Updated, "updated"),
    ] {
        let mut report = report_with_issue();
        set_single_baseline(&mut report, state, None);
        let mut rendered = Vec::new();
        write_report(&mut rendered, &report, OutputFormat::Sarif).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&rendered).unwrap();
        assert_eq!(parsed["runs"][0]["results"][0]["baselineState"], expected);
    }
}

#[test]
fn sarif_uses_subject_location_omits_file_region_and_excludes_orphan_provenance_rules() {
    let mut report = report_with_issue();
    report.provenance.rules.insert(
        "reforge.codebase.orphan_rule".into(),
        RuleProvenance {
            semantic_version: "1.0.0".into(),
            evaluation_digest: "eval-orphan".into(),
        },
    );
    let mut rendered = Vec::new();
    write_report(&mut rendered, &report, OutputFormat::Sarif).unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&rendered).unwrap();
    let result = &parsed["runs"][0]["results"][0];
    let locs = result["locations"].as_array().unwrap();
    assert_eq!(locs.len(), 1);
    assert_eq!(
        locs[0]["physicalLocation"]["artifactLocation"]["uri"],
        "src/lib.rs"
    );
    assert!(locs[0]["physicalLocation"].get("region").is_none());

    let rule_ids: Vec<&str> = parsed["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert!(!rule_ids.contains(&"reforge.codebase.orphan_rule"));

    // Write JSON through public API and ensure Human does not end with double newline.
    let mut json_buf = Vec::new();
    write_report(&mut json_buf, &report, OutputFormat::Json).unwrap();
    assert_eq!(
        reforge_schema::load_report_str(std::str::from_utf8(&json_buf).unwrap()).unwrap(),
        report
    );

    let mut human_buf = Vec::new();
    write_report(&mut human_buf, &report, OutputFormat::Human).unwrap();
    let human_text = String::from_utf8(human_buf).unwrap();
    assert!(human_text.ends_with('\n'));
    assert!(!human_text.ends_with("\n\n"));
}

#[test]
fn human_output_renders_dynamic_schema_baseline_states_suppressions_and_capabilities() {
    let mut report = report_with_issue();
    let present_id = report.issues[0].id.clone();
    let absent_id = "ri7-0123456789abcdef0123".to_owned();
    let missing_unknown_id = "ri7-fedcba9876543210fedc".to_owned();
    report.baseline_comparison = Some(BaselineComparison {
        issues: BTreeMap::from([
            (
                present_id,
                BaselineEntry {
                    state: BaselineState::Unknown,
                    reason: Some("scope_changed".into()),
                },
            ),
            (
                absent_id.clone(),
                BaselineEntry {
                    state: BaselineState::Absent,
                    reason: None,
                },
            ),
            (
                missing_unknown_id.clone(),
                BaselineEntry {
                    state: BaselineState::Unknown,
                    reason: Some("coverage_changed".into()),
                },
            ),
        ]),
    });
    report.suppression = SuppressionSummary {
        evidence_count: 2,
        by_rule: BTreeMap::from([("reforge.codebase.large_file".into(), 2)]),
        unused_config_suppressions: vec!["reforge.codebase.long_function: src/old.rs".into()],
    };

    let mut output = Vec::new();
    write_report(&mut output, &report, OutputFormat::Human).unwrap();
    let output = String::from_utf8(output).unwrap();

    assert!(
        output.contains(&format!("report (schema {REPORT_SCHEMA_VERSION})")),
        "{output}"
    );
    assert!(
        output.contains("baseline: unknown (scope_changed)"),
        "{output}"
    );
    assert!(
        output.contains(&format!("Absent (1): {absent_id}")),
        "{output}"
    );
    assert!(
        output.contains(&format!(
            "- {missing_unknown_id}: unknown (coverage_changed)"
        )),
        "{output}"
    );
    assert!(output.contains("Suppressions:"), "{output}");
    assert!(
        output.contains("reforge.codebase.large_file: 2"),
        "{output}"
    );
    assert!(
        output.contains("unused config suppressions (1):"),
        "{output}"
    );
    assert!(
        output.contains("- reforge.codebase.long_function: src/old.rs"),
        "{output}"
    );
    assert!(output.contains("kind: advisory"), "{output}");
    assert!(output.contains("codebase: observed (1 files)"), "{output}");
    assert!(
        output.contains("language rust: partial (1 files, 1 functions)"),
        "{output}"
    );
    assert!(
        output.contains("capability direct_calls: partial"),
        "{output}"
    );
    assert!(
        output.contains(
            "rule reforge.codebase.large_file: maturity=stable source=enable status=observed"
        ),
        "{output}"
    );
    assert!(output.contains("unresolved_direct_call (1): one call could not be resolved"));
}

#[test]
fn human_output_renders_new_and_updated_baseline_states() {
    for (state, expected) in [
        (BaselineState::New, "baseline: new"),
        (BaselineState::Updated, "baseline: updated"),
    ] {
        let mut report = report_with_issue();
        set_single_baseline(&mut report, state, None);
        let mut output = Vec::new();
        write_report(&mut output, &report, OutputFormat::Human).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains(expected), "{output}");
    }
}

#[test]
fn human_output_summarizes_disabled_rules_without_losing_machine_coverage() {
    let mut report = report_with_issue();
    let rule_exec = |enabled_source| RuleExecution {
        maturity: RuleMaturity::Preview,
        enabled_source,
        status: CoverageStatus::Observed,
        observations: Vec::new(),
        limitations: Vec::new(),
    };
    report.coverage.get_mut("codebase").unwrap().rules = BTreeMap::from([
        (
            "reforge.codebase.large_file".into(),
            rule_exec(RuleActivation::Enable),
        ),
        (
            "reforge.codebase.long_function".into(),
            rule_exec(RuleActivation::Disabled),
        ),
    ]);
    report.provenance = test_provenance(&report.coverage, &report.issues);

    let mut output = Vec::new();
    write_report(&mut output, &report, OutputFormat::Human).unwrap();
    let output = String::from_utf8(output).unwrap();

    assert!(output.contains("rule reforge.codebase.large_file"));
    assert!(!output.contains("rule reforge.codebase.long_function"));
    assert!(output.contains("1 disabled rule(s) omitted; JSON retains full coverage"));
    assert!(!output.contains("YAML"));

    let json = serde_json::to_value(&report).unwrap();
    assert!(json["coverage"]["codebase"]["rules"]["reforge.codebase.long_function"].is_object());
}

#[test]
fn human_output_renders_locations_and_measurements() {
    let mut evidence = Evidence::new(
        "reforge.codebase.long_function",
        "fn:src/a.rs:entry",
        "function has 120 lines",
    );
    evidence.locations.push(Location {
        path: "src/a.rs".into(),
        line: Some(12),
        symbol: Some("entry".into()),
    });
    evidence.measurements.push(Measurement {
        name: "function.loc".into(),
        value: 120.0,
        threshold: Some(80.0),
        comparison: Some(ThresholdComparison::Gt),
        unit: "lines".into(),
    });
    let coverage = BTreeMap::from([(
        "codebase".into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 2,
            languages: BTreeMap::new(),
            rules: BTreeMap::from([(
                "reforge.codebase.long_function".into(),
                active_rule(RuleMaturity::Stable),
            )]),
            limitations: Vec::new(),
        },
    )]);
    let issues = vec![Issue::new(IssueInput {
        kind: IssueKind::Advisory,
        analysis: "codebase".into(),
        family: "reforge.codebase.function_readability".into(),
        subject: Subject::Symbol {
            entity: EntityRef::new("sym:entry", "src/a.rs", Some("entry".into())),
        },
        title: "Long function".into(),
        guidance: "Extract helpers".into(),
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
        provenance: test_provenance(&coverage, &issues),
        suppression: SuppressionSummary::default(),
        coverage,
        issues,
    });

    let mut output = Vec::new();
    write_report(&mut output, &report, OutputFormat::Human).unwrap();
    let output = String::from_utf8(output).unwrap();

    assert!(output.contains("locations: src/a.rs:12 (entry)"));
    assert!(output.contains("measurements: function.loc=120 lines (threshold: > 80)"));
}

#[path = "tests/format_tests.rs"]
mod format_tests;
