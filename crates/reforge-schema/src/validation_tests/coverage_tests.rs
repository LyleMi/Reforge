use super::*;

#[test]
fn coverage_unknown_reason_does_not_short_circuit_past_analysis_or_language_changes() {
    let mut baseline = large_file_report();
    baseline
        .coverage
        .get_mut("codebase")
        .unwrap()
        .languages
        .insert(
            "rust".into(),
            LanguageCoverage {
                status: CoverageStatus::Observed,
                files: 2,
                functions: 5,
                capabilities: BTreeMap::from([(
                    "direct_calls".into(),
                    CapabilityReceipt {
                        status: CoverageStatus::Observed,
                        limitations: Vec::new(),
                    },
                )]),
                limitations: Vec::new(),
            },
        );
    let id = baseline.issues[0].id.clone();

    // Inventory growth remains comparable.
    let mut inventory_growth = baseline.clone();
    inventory_growth
        .coverage
        .get_mut("codebase")
        .unwrap()
        .languages
        .get_mut("rust")
        .unwrap()
        .files = 10;
    assert_eq!(
        inventory_growth.compare_to(&baseline).unwrap().issues[&id].state,
        BaselineState::Unchanged
    );

    // Analysis status drop must produce Unknown even if the rule execution stayed Observed.
    let mut analysis_partial = baseline.clone();
    let cov = analysis_partial.coverage.get_mut("codebase").unwrap();
    cov.status = CoverageStatus::Partial;
    cov.limitations.push(CoverageLimitation {
        code: "parse_failure".into(),
        count: 1,
        message: "parse failed".into(),
    });
    assert_eq!(
        analysis_partial.compare_to(&baseline).unwrap().issues[&id].state,
        BaselineState::Unknown
    );
    assert_eq!(
        analysis_partial.compare_to(&baseline).unwrap().issues[&id]
            .reason
            .as_deref(),
        Some("coverage_changed")
    );

    // Language status/capability change must produce Unknown even if rule execution stayed Observed.
    let mut lang_cap_drop = baseline.clone();
    lang_cap_drop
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
    assert_eq!(
        lang_cap_drop.compare_to(&baseline).unwrap().issues[&id].state,
        BaselineState::Unknown
    );

    let mut lang_removed = baseline.clone();
    lang_removed
        .coverage
        .get_mut("codebase")
        .unwrap()
        .languages
        .clear();
    assert_eq!(
        lang_removed.compare_to(&baseline).unwrap().issues[&id].state,
        BaselineState::Unknown
    );
}

#[test]
fn observed_and_not_applicable_rule_coverage_are_not_comparable() {
    let rule_exec = |status| RuleExecution {
        status,
        maturity: RuleMaturity::Preview,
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
    let entry = &current.compare_to(&baseline).unwrap().issues[&baseline.issues[0].id];
    assert_eq!(entry.state, BaselineState::Unknown);
    assert_eq!(entry.reason.as_deref(), Some("coverage_changed"));
}

#[test]
fn partial_unsupported_language_rule_coverage_is_comparable_only_when_unchanged() {
    let unsupported = |count| RuleExecution {
        status: CoverageStatus::Partial,
        maturity: RuleMaturity::Preview,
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
        same.compare_to(&baseline).unwrap().issues[&baseline.issues[0].id].state,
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
        changed_count.compare_to(&baseline).unwrap().issues[&baseline.issues[0].id].state,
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
        parse_failed.compare_to(&baseline).unwrap().issues[&baseline.issues[0].id].state,
        BaselineState::Unknown
    );
}

#[test]
fn dataflow_static_unsupported_capabilities_remain_comparable_until_coverage_changes() {
    let make_dataflow_report = |direct_calls: CapabilityReceipt,
                                field_flow: CapabilityReceipt,
                                lang_limitations: Vec<CoverageLimitation>,
                                with_issue: bool| {
        let coverage = BTreeMap::from([(
            "dataflow".into(),
            AnalysisCoverage {
                status: CoverageStatus::Observed,
                scanned_files: 2,
                languages: BTreeMap::from([(
                    "rust".into(),
                    LanguageCoverage {
                        status: CoverageStatus::Partial,
                        files: 2,
                        functions: 4,
                        capabilities: BTreeMap::from([
                            (
                                "syntax".into(),
                                CapabilityReceipt {
                                    status: CoverageStatus::Observed,
                                    limitations: Vec::new(),
                                },
                            ),
                            ("direct_calls".into(), direct_calls),
                            ("field_flow".into(), field_flow),
                            (
                                "dynamic_dispatch".into(),
                                CapabilityReceipt {
                                    status: CoverageStatus::Unsupported,
                                    limitations: vec![CoverageLimitation {
                                        code: "dynamic_dispatch_unsupported".into(),
                                        count: 1,
                                        message: "dynamic dispatch not resolved".into(),
                                    }],
                                },
                            ),
                        ]),
                        limitations: lang_limitations,
                    },
                )]),
                rules: BTreeMap::from([(
                    "reforge.dataflow.adapter_flow_bypass".into(),
                    observed_rule(),
                )]),
                limitations: Vec::new(),
            },
        )]);
        let issues = if with_issue {
            vec![Issue::new(IssueInput {
                kind: IssueKind::Advisory,
                analysis: "dataflow".into(),
                family: "reforge.dataflow.boundary_integrity".into(),
                subject: Subject::File {
                    entity: EntityRef::new("file", "src/app.rs", None),
                },
                title: "Bypass".into(),
                guidance: "Route via adapter".into(),
                evidence: vec![Evidence::new(
                    "reforge.dataflow.adapter_flow_bypass",
                    "flow:http:a:b",
                    "bypass",
                )],
            })]
        } else {
            Vec::new()
        };
        Report::new(ReportInput {
            producer: Producer {
                name: "reforge.analyze".into(),
                version: "0.5.0".into(),
                revision: None,
            },
            target: Target {
                root: "/tmp/checkout".into(),
                workspace_identity: "rw5-dataflow".into(),
                source_revision: None,
            },
            provenance: default_provenance(&coverage, &issues),
            suppression: SuppressionSummary::default(),
            coverage,
            issues,
        })
    };

    let observed_cap = || CapabilityReceipt {
        status: CoverageStatus::Observed,
        limitations: Vec::new(),
    };
    let unsupported_field = || CapabilityReceipt {
        status: CoverageStatus::Unsupported,
        limitations: vec![CoverageLimitation {
            code: "field_flow_unsupported".into(),
            count: 1,
            message: "field flow not exact".into(),
        }],
    };
    let partial_unresolved = |count| CapabilityReceipt {
        status: CoverageStatus::Partial,
        limitations: vec![CoverageLimitation {
            code: "unresolved_flow_edge".into(),
            count,
            message: "unresolved flow edges".into(),
        }],
    };

    let baseline = make_dataflow_report(observed_cap(), unsupported_field(), Vec::new(), true);
    baseline.validate().unwrap();
    let id = baseline.issues[0].id.clone();

    // Identical Dataflow coverage remains comparable (Unchanged and Absent).
    assert_eq!(
        baseline.compare_to(&baseline).unwrap().issues[&id].state,
        BaselineState::Unchanged
    );
    let mut resolved = make_dataflow_report(observed_cap(), unsupported_field(), Vec::new(), false);
    resolved
        .coverage
        .get_mut("dataflow")
        .unwrap()
        .languages
        .get_mut("rust")
        .unwrap()
        .files = 5;
    assert_eq!(
        resolved.compare_to(&baseline).unwrap().issues[&id].state,
        BaselineState::Absent
    );

    // Capability downgrade to Partial becomes Unknown and triggers coverage_downgrades.
    let downgraded =
        make_dataflow_report(partial_unresolved(1), unsupported_field(), Vec::new(), true);
    assert_eq!(downgraded.coverage_downgrades(&baseline), ["dataflow"]);
    assert_eq!(
        downgraded.compare_to(&baseline).unwrap().issues[&id].state,
        BaselineState::Unknown
    );

    // Identical Partial unresolved_flow_edge on both sides is still Unknown.
    assert_eq!(
        downgraded.compare_to(&downgraded).unwrap().issues[&id].state,
        BaselineState::Unknown
    );

    // Static capability status change (Unsupported -> Observed) becomes Unknown.
    let upgraded_cap = make_dataflow_report(observed_cap(), observed_cap(), Vec::new(), true);
    assert_eq!(
        upgraded_cap.compare_to(&baseline).unwrap().issues[&id].state,
        BaselineState::Unknown
    );

    // Language parse_failure limitation becomes Unknown.
    let parse_failed = make_dataflow_report(
        observed_cap(),
        unsupported_field(),
        vec![CoverageLimitation {
            code: "parse_failure".into(),
            count: 1,
            message: "parse error".into(),
        }],
        true,
    );
    assert_eq!(
        parse_failed.compare_to(&baseline).unwrap().issues[&id].state,
        BaselineState::Unknown
    );

    // Unexplained Partial language without any Unsupported capability is never comparable.
    let mut unexplained_partial = baseline.clone();
    let rust = unexplained_partial
        .coverage
        .get_mut("dataflow")
        .unwrap()
        .languages
        .get_mut("rust")
        .unwrap();
    rust.capabilities.clear();
    assert_eq!(
        unexplained_partial
            .compare_to(&unexplained_partial)
            .unwrap()
            .issues[&id]
            .state,
        BaselineState::Unknown
    );
}

#[test]
fn unchanged_unrelated_language_parse_failure_does_not_block_rule_comparison_but_changes_do() {
    let parse_lim = |count| CoverageLimitation {
        code: "parse_failure".into(),
        count,
        message: "source files could not be parsed".into(),
    };
    let mut baseline = large_file_report();
    let cov = baseline.coverage.get_mut("codebase").unwrap();
    cov.status = CoverageStatus::Partial;
    cov.limitations = vec![parse_lim(1)];
    cov.languages.insert(
        "bash".into(),
        LanguageCoverage {
            status: CoverageStatus::Partial,
            files: 1,
            functions: 0,
            capabilities: BTreeMap::new(),
            limitations: vec![parse_lim(1)],
        },
    );
    let id = baseline.issues[0].id.clone();

    // Identical pre-existing parse failure in an unrelated language keeps clean rule comparable.
    assert_eq!(
        baseline.compare_to(&baseline).unwrap().issues[&id].state,
        BaselineState::Unchanged
    );

    // Any increase in the analysis/language parse failure count becomes Unknown.
    let mut more_failures = baseline.clone();
    let cov = more_failures.coverage.get_mut("codebase").unwrap();
    cov.limitations = vec![parse_lim(2)];
    cov.languages.get_mut("bash").unwrap().limitations = vec![parse_lim(2)];
    assert_eq!(
        more_failures.compare_to(&baseline).unwrap().issues[&id].state,
        BaselineState::Unknown
    );

    // If the rule itself reports a parse failure (even identical on both sides), stay Unknown.
    let mut rule_parse_failed = baseline.clone();
    let rule = rule_parse_failed
        .coverage
        .get_mut("codebase")
        .unwrap()
        .rules
        .get_mut("reforge.codebase.large_file")
        .unwrap();
    rule.status = CoverageStatus::Partial;
    rule.limitations = vec![parse_lim(1)];
    assert_eq!(
        rule_parse_failed
            .compare_to(&rule_parse_failed)
            .unwrap()
            .issues[&id]
            .state,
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
