use super::*;

mod conversion;
mod coverage;
mod provenance;

use conversion::{aggregate_issues, selected_detections};
use coverage::{analysis_coverage, suppression_summary};
use provenance::report_provenance;

pub(super) fn build_report(run: RunResult, root: &Path, config: &Config) -> Report {
    let detections = selected_detections(&run, config);
    let issues = aggregate_issues(&detections, config);
    let coverage = analysis_coverage(&run, config);
    let suppression = suppression_summary(&run, config);
    let provenance = report_provenance(&run, config);
    Report::new(reforge_schema::ReportInput {
        producer: Producer {
            name: "reforge.analyze".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            revision: option_env!("REFORGE_BUILD_REVISION").map(str::to_owned),
        },
        target: Target {
            root: crate::pathing::display_path(root),
            workspace_identity: crate::pathing::workspace_identity(root),
            source_revision: run.source_revision.clone(),
        },
        provenance,
        suppression,
        coverage,
        issues,
    })
}

pub(super) fn unified_rule(kind: Rule) -> String {
    kind.rule_id().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence_analysis::DetectedEvidenceInput;
    use crate::model::{DetectedMeasurement, MetricId};
    use reforge_schema::{
        AnalysisCoverage, AnalysisProvenance, CoverageStatus, Producer, ReportInput,
        ReportProvenance, RuleActivation, RuleProvenance, SuppressionSummary, Target, issue_id,
    };

    fn test_coverage_for_issues(
        scanned_files: usize,
        issues: &[Issue],
    ) -> BTreeMap<String, AnalysisCoverage> {
        let mut rules = BTreeMap::new();
        for issue in issues {
            for evidence in &issue.evidence {
                rules.entry(evidence.rule.clone()).or_insert_with(|| {
                    RuleExecution {
                        status: CoverageStatus::Observed,
                        maturity: reforge_schema::RuleMaturity::Preview,
                        enabled_source: RuleActivation::Enable,
                        observations: Vec::new(),
                        limitations: Vec::new(),
                    }
                });
            }
        }
        BTreeMap::from([(
            ANALYSIS_CODEBASE.into(),
            AnalysisCoverage {
                status: CoverageStatus::Observed,
                scanned_files,
                languages: BTreeMap::new(),
                rules,
                limitations: Vec::new(),
            },
        )])
    }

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
                        config_digest: format!("cfg7-{analysis}"),
                        policy_digest: format!("pol7-{analysis}"),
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
                        evaluation_digest: format!("eval7-{rule}"),
                    },
                )
            })
            .collect();
        ReportProvenance {
            identity_scheme: reforge_schema::IDENTITY_SCHEME.into(),
            scope_digest: "scope7-test".into(),
            analyses,
            rules,
        }
    }

    fn detected(kind: Rule, metric: DetectedMeasurement) -> DetectedEvidence {
        let input =
            DetectedEvidenceInput::new(kind, "src/lib.rs", Some(10), "evidence", vec![metric]);
        let input = if matches!(kind, Rule::LongFunction | Rule::ComplexFunction) {
            input.with_symbol_subject("function", "sample", Some("arity:0".into()))
        } else {
            input.with_file_subject()
        };
        DetectedEvidence::from(input)
    }

    #[test]
    fn aggregation_uses_narrow_family_guidance_independent_of_evidence_order() {
        let long = detected(
            Rule::LongFunction,
            DetectedMeasurement::threshold(MetricId::FunctionLoc, 90, 80, "lines"),
        );
        let complex = detected(
            Rule::ComplexFunction,
            DetectedMeasurement::threshold(MetricId::FunctionComplexity, 16, 15, "branches"),
        );
        let detections = vec![&complex, &long];
        let issues = aggregate_issues(&detections, &Config::defaults());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].family, "reforge.codebase.function_readability");
        assert_eq!(
            issues[0].guidance,
            IssueFamily::FunctionReadability.guidance()
        );
    }

    #[test]
    fn aggregation_merges_policy_and_advisory_rules_sharing_family_and_subject_into_policy() {
        let long = detected(
            Rule::LongFunction,
            DetectedMeasurement::threshold(MetricId::FunctionLoc, 90, 80, "lines"),
        );
        let complex = detected(
            Rule::ComplexFunction,
            DetectedMeasurement::threshold(MetricId::FunctionComplexity, 16, 15, "branches"),
        );
        let mut config = Config::defaults();
        config
            .rules
            .enforced
            .insert("reforge.codebase.long_function".into());
        config
            .rules
            .enabled
            .insert("reforge.codebase.complex_function".into());

        let detections = vec![&complex, &long];
        let issues = aggregate_issues(&detections, &config);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].kind, reforge_schema::IssueKind::Policy);
        assert_eq!(issues[0].evidence.len(), 2);

        let coverage = test_coverage_for_issues(1, &issues);
        let report = Report::new(ReportInput {
            producer: Producer {
                name: "reforge.analyze".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                revision: None,
            },
            target: Target {
                root: "/workspace".into(),
                workspace_identity: "rw5-policy-merge".into(),
                source_revision: None,
            },
            provenance: test_provenance(&coverage, &issues),
            suppression: SuppressionSummary::default(),
            coverage,
            issues,
        });
        report.validate().unwrap();
    }

    #[test]
    fn aggregation_keeps_subject_anchor_stable_when_colliding_detection_disappears() {
        let mut arrow_one = DetectedEvidence::from(
            DetectedEvidenceInput::new(
                Rule::LongFunction,
                "src/app.ts",
                Some(10),
                "first arrow",
                vec![DetectedMeasurement::threshold(
                    MetricId::FunctionLoc,
                    95,
                    80,
                    "lines",
                )],
            )
            .with_symbol_subject("function", "<anonymous>", Some("arity:1".into())),
        );
        arrow_one.semantic_anchor = "typescript:function:src/app.ts::<anonymous>:arity:1#1".into();

        let mut arrow_one_complex = DetectedEvidence::from(
            DetectedEvidenceInput::new(
                Rule::ComplexFunction,
                "src/app.ts",
                Some(10),
                "first arrow complex",
                vec![DetectedMeasurement::threshold(
                    MetricId::FunctionComplexity,
                    18,
                    15,
                    "branches",
                )],
            )
            .with_symbol_subject("function", "<anonymous>", Some("arity:1".into())),
        );
        arrow_one_complex.semantic_anchor =
            "typescript:function:src/app.ts::<anonymous>:arity:1#1".into();

        let mut arrow_two = DetectedEvidence::from(
            DetectedEvidenceInput::new(
                Rule::LongFunction,
                "src/app.ts",
                Some(120),
                "second arrow",
                vec![DetectedMeasurement::threshold(
                    MetricId::FunctionLoc,
                    105,
                    80,
                    "lines",
                )],
            )
            .with_symbol_subject("function", "<anonymous>", Some("arity:1".into())),
        );
        arrow_two.semantic_anchor = "typescript:function:src/app.ts::<anonymous>:arity:1#2".into();

        let both = aggregate_issues(
            &[&arrow_two, &arrow_one, &arrow_one_complex],
            &Config::defaults(),
        );
        assert_eq!(both.len(), 2);
        let total_evidence: usize = both.iter().map(|issue| issue.evidence.len()).sum();
        assert_eq!(total_evidence, 3);

        let only_second = aggregate_issues(&[&arrow_two], &Config::defaults());
        assert_eq!(only_second.len(), 1);
        assert!(both.iter().any(|issue| issue.id == only_second[0].id));

        // Even if two raw detections arrive with an identical semantic_anchor,
        // removing one must NEVER mutate the surviving issue's subject anchor or ID.
        let mut raw_a = arrow_one.clone();
        raw_a.semantic_anchor = "typescript:function:src/app.ts::<anonymous>:arity:1".into();
        let mut raw_b = arrow_two.clone();
        raw_b.semantic_anchor = "typescript:function:src/app.ts::<anonymous>:arity:1".into();
        let raw_both = aggregate_issues(&[&raw_a, &raw_b], &Config::defaults());
        let raw_single = aggregate_issues(&[&raw_b], &Config::defaults());
        assert_eq!(raw_both.len(), 1);
        assert_eq!(raw_both[0].evidence.len(), 2);
        assert_eq!(raw_both[0].id, raw_single[0].id);

        let coverage = test_coverage_for_issues(1, &both);
        let report = Report::new(ReportInput {
            producer: Producer {
                name: "reforge.analyze".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                revision: None,
            },
            target: Target {
                root: "/workspace".into(),
                workspace_identity: "rw5-collision-test".into(),
                source_revision: None,
            },
            provenance: test_provenance(&coverage, &both),
            suppression: SuppressionSummary::default(),
            coverage,
            issues: both,
        });
        report.validate().unwrap();
    }

    #[test]
    fn fixing_first_anonymous_arrow_preserves_second_arrows_issue_id_end_to_end() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "reforge-anon-anchor-stable-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let long_body = "  const v = x + 1;\n".repeat(10);
        let before_src = format!(
            "const fns = [\n  (x: number) => {{\n{long_body}  return x;\n}},\n  (x: number) => {{\n{long_body}  return x;\n}},\n];\n"
        );
        let after_src = format!(
            "const fns = [\n  (x: number) => {{ return x; }},\n  (x: number) => {{\n{long_body}  return x;\n}},\n];\n"
        );
        let config = Config::parse_toml(
            "version = 2\n[rules]\nenable = [\"reforge.codebase.long_function\"]\n[codebase]\nmax-function-lines = 5\n",
        )
        .unwrap();

        std::fs::write(root.join("app.ts"), before_src).unwrap();
        let before = analyze(&AnalyzeOptions {
            root: root.clone(),
            config: config.clone(),
            reproducible: true,
            metrics_output: None,
            flow_ir_output: None,
            diagnostics_output: None,
        })
        .unwrap();
        assert_eq!(before.issues.len(), 2);

        std::fs::write(root.join("app.ts"), after_src).unwrap();
        let after = analyze(&AnalyzeOptions {
            root: root.clone(),
            config,
            reproducible: true,
            metrics_output: None,
            flow_ir_output: None,
            diagnostics_output: None,
        })
        .unwrap();
        assert_eq!(after.issues.len(), 1);
        assert!(
            before.issues.iter().any(|issue| issue.id == after.issues[0].id),
            "fixing first anonymous arrow must keep second arrow's issue ID stable"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn aggregation_does_not_merge_different_families_on_the_same_subject() {
        let large = detected(
            Rule::LargeFile,
            DetectedMeasurement::threshold(MetricId::FileLoc, 900, 800, "lines"),
        );
        let imports = detected(
            Rule::ImportHeavyFile,
            DetectedMeasurement::threshold(MetricId::FileImports, 40, 35, "imports"),
        );
        let detections = vec![&large, &imports];
        assert_eq!(aggregate_issues(&detections, &Config::defaults()).len(), 2);
    }

    #[test]
    fn aggregation_merges_file_rules_with_different_lines_when_anchors_do_not_collide() {
        let large = DetectedEvidence::from(
            DetectedEvidenceInput::new(
                Rule::LargeFile,
                "src/monolith.js",
                Some(1),
                "large file",
                vec![DetectedMeasurement::threshold(
                    MetricId::FileLoc,
                    900,
                    800,
                    "lines",
                )],
            )
            .with_file_subject(),
        );
        let cohesion = DetectedEvidence::from(
            DetectedEvidenceInput::new(
                Rule::LowModuleCohesion,
                "src/monolith.js",
                None,
                "low cohesion",
                vec![DetectedMeasurement::threshold(
                    MetricId::FileModuleFunctionCount,
                    25,
                    20,
                    "functions",
                )],
            )
            .with_file_subject(),
        );
        let detections = vec![&large, &cohesion];
        let issues = aggregate_issues(&detections, &Config::defaults());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].evidence.len(), 2);
    }

    #[test]
    fn c_files_and_mixed_dataflow_workspaces_report_honest_partial_coverage() {
        let root = std::env::temp_dir().join(format!(
            "reforge-honest-cov-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("helper.h"), "int helper(void);\n").unwrap();
        std::fs::write(
            root.join("main.c"),
            "#include \"helper.h\"\nint main(void) { return 0; }\n",
        )
        .unwrap();
        std::fs::write(root.join("lib.rs"), "fn entry() {}\n").unwrap();

        let config = Config::parse_toml(
            "version = 2\n[analysis]\nenabled = [\"codebase\", \"dataflow\"]\n[rules]\nenable = [\"reforge.codebase.long_function\", \"reforge.codebase.dependency_cycle\", \"reforge.dataflow.excessive_relay\"]\n[codebase]\nchurn = \"off\"\n",
        )
        .unwrap();
        let report = analyze(&AnalyzeOptions {
            root: root.clone(),
            config,
            reproducible: true,
            metrics_output: None,
            flow_ir_output: None,
            diagnostics_output: None,
        })
        .unwrap();
        report.validate().unwrap();
        assert!(!report.target.root.starts_with(r"\\?\"));
        assert!(!report.target.root.starts_with("//?/"));

        let codebase_cov = &report.coverage["codebase"];
        assert_eq!(codebase_cov.status, CoverageStatus::Partial);
        assert!(
            codebase_cov
                .limitations
                .iter()
                .any(|lim| lim.code == "unsupported_language" && lim.count == 2)
        );
        let codebase_langs = &codebase_cov.languages;
        assert!(codebase_langs.contains_key("c"));
        assert!(!codebase_langs.contains_key("cpp"));
        assert_eq!(codebase_langs["c"].files, 2);
        assert_eq!(codebase_langs["c"].status, CoverageStatus::Partial);
        assert_eq!(
            codebase_langs["c"].limitations[0].code,
            "unsupported_language"
        );

        let long_fn_cov = &codebase_cov.rules["reforge.codebase.long_function"];
        assert_eq!(long_fn_cov.status, CoverageStatus::Partial);
        assert_eq!(long_fn_cov.observations[0].count, 1);
        assert_eq!(long_fn_cov.limitations[0].code, "unsupported_language");
        assert_eq!(long_fn_cov.limitations[0].count, 2);

        let dep_cycle_cov = &codebase_cov.rules["reforge.codebase.dependency_cycle"];
        assert_eq!(dep_cycle_cov.status, CoverageStatus::Observed);
        assert_eq!(dep_cycle_cov.observations[0].count, 3);

        let dataflow_cov = &report.coverage["dataflow"];
        assert_eq!(dataflow_cov.status, CoverageStatus::Partial);
        assert!(
            dataflow_cov
                .limitations
                .iter()
                .any(|lim| lim.code == "unsupported_language" && lim.count == 2)
        );
        let relay_cov = &dataflow_cov.rules["reforge.dataflow.excessive_relay"];
        assert_eq!(relay_cov.status, CoverageStatus::Partial);
        assert!(
            relay_cov
                .limitations
                .iter()
                .any(|lim| lim.code == "unsupported_language" && lim.count == 2)
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn root_directory_finding_projects_to_a_valid_repository_subject() {
        let root = DetectedEvidence::from(
            DetectedEvidenceInput::new(
                Rule::LargeDirectory,
                ".",
                None,
                "repository root contains too many source files",
                vec![DetectedMeasurement::threshold(
                    MetricId::DirectorySourceFiles,
                    101,
                    100,
                    "files",
                )],
            )
            .with_directory_subject(),
        );
        let detections = vec![&root];
        let issues = aggregate_issues(&detections, &Config::defaults());

        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].subject, Subject::Repository);
        assert_eq!(
            issues[0].id,
            issue_id(&issues[0].family, &Subject::Repository)
        );

        let coverage = test_coverage_for_issues(101, &issues);
        let report = Report::new(ReportInput {
            producer: Producer {
                name: "reforge.analyze".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                revision: None,
            },
            target: Target {
                root: "/workspace".into(),
                workspace_identity: "rw5-root-subject-test".into(),
                source_revision: None,
            },
            provenance: test_provenance(&coverage, &issues),
            suppression: SuppressionSummary::default(),
            coverage,
            issues,
        });

        report.validate().unwrap();
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["issues"][0]["subject"]["kind"], "repository");
        let round_trip: Report = serde_json::from_value(json).unwrap();
        round_trip.validate().unwrap();
        assert_eq!(round_trip.issues[0].id, report.issues[0].id);
    }

    #[test]
    fn isolated_and_combined_dataflow_coverage_match_with_unsupported_script_languages() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "reforge-df-parity-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("lib.rs"), "pub fn entry() {}\n").unwrap();
        std::fs::write(
            root.join("build.sh"),
            "#!/usr/bin/env bash\nhelper() { echo ok; }\n",
        )
        .unwrap();
        std::fs::write(root.join("broken.sh"), "if then\n").unwrap();

        let run = |enabled: &str| {
            let config = Config::parse_toml(&format!(
                "version = 2\n[analysis]\nenabled = [{enabled}]\n[rules]\nenable = [\"reforge.codebase.long_function\"]\n[codebase]\nchurn = \"off\"\n"
            ))
            .unwrap();
            analyze(&AnalyzeOptions {
                root: root.clone(),
                config,
                reproducible: true,
                metrics_output: None,
                flow_ir_output: None,
                diagnostics_output: None,
            })
            .unwrap()
        };

        let isolated = run("\"dataflow\"");
        let combined = run("\"codebase\", \"dataflow\"");
        assert_eq!(
            isolated.coverage["dataflow"], combined.coverage["dataflow"],
            "isolated and combined dataflow coverage must be identical even when unsupported languages define functions or fail to parse"
        );
        assert_eq!(combined.coverage["dataflow"].languages["bash"].functions, 0);
        assert_eq!(combined.coverage["codebase"].languages["bash"].functions, 1);

        let _ = std::fs::remove_dir_all(root);
    }
}
