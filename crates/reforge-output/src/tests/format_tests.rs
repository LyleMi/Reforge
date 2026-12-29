use super::*;

#[test]
fn sarif_is_deterministic_percent_encodes_uris_emits_unique_names_and_skips_disabled_rules() {
    let make_report = |long_anchor: &str, complex_anchor: &str| {
        let mut long_ev = Evidence::new(
            "reforge.codebase.long_function",
            long_anchor,
            "function has 120 lines",
        );
        long_ev.locations.push(Location {
            path: "src/my dir/file#1 [id].rs".into(),
            line: Some(0),
            symbol: Some("big_fn".into()),
        });
        long_ev.locations.push(Location {
            path: "src/helper 100%.rs".into(),
            line: Some(42),
            symbol: Some("helper_fn".into()),
        });
        let mut complex_ev = Evidence::new(
            "reforge.codebase.complex_function",
            complex_anchor,
            "function has complexity 20",
        );
        complex_ev.locations.push(Location {
            path: "src/café.rs".into(),
            line: Some(15),
            symbol: Some("big_fn".into()),
        });

        let coverage = BTreeMap::from([
            (
                "codebase".into(),
                AnalysisCoverage {
                    status: CoverageStatus::Observed,
                    scanned_files: 2,
                    languages: BTreeMap::new(),
                    rules: BTreeMap::from([
                        (
                            "reforge.codebase.long_function".into(),
                            active_rule(RuleMaturity::Stable),
                        ),
                        (
                            "reforge.codebase.complex_function".into(),
                            active_rule(RuleMaturity::Stable),
                        ),
                        (
                            "reforge.codebase.shared_leaf".into(),
                            active_rule(RuleMaturity::Preview),
                        ),
                        (
                            "acme.codebase.foo_bar".into(),
                            active_rule(RuleMaturity::Preview),
                        ),
                        (
                            "acme.codebase.foo-bar".into(),
                            active_rule(RuleMaturity::Preview),
                        ),
                        (
                            "reforge.codebase.disabled_rule".into(),
                            RuleExecution {
                                status: CoverageStatus::NotApplicable,
                                maturity: RuleMaturity::Preview,
                                enabled_source: RuleActivation::Disabled,
                                observations: Vec::new(),
                                limitations: Vec::new(),
                            },
                        ),
                    ]),
                    limitations: Vec::new(),
                },
            ),
            (
                "acme.custom".into(),
                AnalysisCoverage {
                    status: CoverageStatus::Observed,
                    scanned_files: 2,
                    languages: BTreeMap::new(),
                    rules: BTreeMap::from([(
                        "acme.custom.shared_leaf".into(),
                        active_rule(RuleMaturity::Preview),
                    )]),
                    limitations: Vec::new(),
                },
            ),
        ]);
        let issues = vec![Issue::new(IssueInput {
            kind: IssueKind::Policy,
            analysis: "codebase".into(),
            family: "reforge.codebase.function_readability".into(),
            subject: Subject::Symbol {
                entity: EntityRef::new("sym:fn:a", "src/lib.rs", Some("big_fn".into())),
            },
            title: "Function readability: big_fn in src/lib.rs".into(),
            guidance: "Reduce the function to named responsibilities.".into(),
            evidence: vec![long_ev, complex_ev],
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
    };

    // Varying anchors changes SHA-256 evidence.id sort order, yet SARIF primary rule/location stay identical.
    let a = sarif(&make_report("anchor-1", "anchor-2"));
    let b = sarif(&make_report("anchor-99", "anchor-0"));
    let res_a = &a["runs"][0]["results"][0];
    let res_b = &b["runs"][0]["results"][0];
    assert_eq!(res_a["ruleId"], "reforge.codebase.complex_function");
    assert_eq!(res_a["ruleId"], res_b["ruleId"]);
    assert_eq!(res_a["locations"], res_b["locations"]);
    assert_eq!(
        res_a["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "src/caf%C3%A9.rs"
    );
    assert_eq!(
        res_a["locations"][0]["physicalLocation"]["region"]["startLine"],
        15
    );

    let related = res_a["relatedLocations"].as_array().unwrap();
    assert_eq!(related.len(), 2);
    assert_eq!(
        related[0]["physicalLocation"]["artifactLocation"]["uri"],
        "src/helper%20100%25.rs"
    );
    assert_eq!(
        related[1]["physicalLocation"]["artifactLocation"]["uri"],
        "src/my%20dir/file%231%20%5Bid%5D.rs"
    );
    assert_eq!(related[1]["physicalLocation"]["region"]["startLine"], 1);

    let rules = a["runs"][0]["tool"]["driver"]["rules"].as_array().unwrap();
    let rule_ids = rules
        .iter()
        .map(|rule| rule["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(!rule_ids.contains(&"reforge.codebase.disabled_rule"));
    let rule_names = rules
        .iter()
        .map(|rule| rule["name"].as_str().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        rule_names.len(),
        rules.len(),
        "expected unique SARIF rule names: {rules:?}"
    );
}
