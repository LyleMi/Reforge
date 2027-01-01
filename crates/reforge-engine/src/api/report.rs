use std::path::Path;

use reforge_schema::{Producer, Report, Target};

use crate::config::Config;
use crate::model::RunResult;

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
    let report = Report::new(reforge_schema::ReportInput {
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
    });
    debug_assert!(
        report.validate().is_ok(),
        "build_report produced an invalid report: {:?}",
        report.validate().err()
    );
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{AnalyzeOptions, analyze};
    use crate::evidence_analysis::DetectedEvidenceInput;
    use crate::model::{DetectedEvidence, DetectedMeasurement, IssueFamily, MetricId, Rule};
    use reforge_schema::{
        ANALYSIS_CODEBASE, AnalysisCoverage, AnalysisProvenance, CoverageStatus, EntityRef, Issue,
        ReportInput, ReportProvenance, RuleActivation, RuleExecution, RuleProvenance, Subject,
        SuppressionSummary, issue_id,
    };
    use std::collections::{BTreeMap, BTreeSet};

    fn test_report(workspace_identity: &str, issues: Vec<Issue>) -> Report {
        let rule_ids: BTreeSet<&str> = issues
            .iter()
            .flat_map(|i| i.evidence.iter().map(|e| e.rule.as_str()))
            .collect();
        let rules_cov = rule_ids
            .iter()
            .map(|&r| {
                (
                    r.to_owned(),
                    RuleExecution {
                        status: CoverageStatus::Observed,
                        maturity: reforge_schema::RuleMaturity::Stable,
                        enabled_source: RuleActivation::Enable,
                        observations: Vec::new(),
                        limitations: Vec::new(),
                    },
                )
            })
            .collect();
        let coverage = BTreeMap::from([(
            ANALYSIS_CODEBASE.into(),
            AnalysisCoverage {
                status: CoverageStatus::Observed,
                scanned_files: 1,
                languages: BTreeMap::new(),
                rules: rules_cov,
                limitations: Vec::new(),
            },
        )]);
        let provenance = ReportProvenance {
            identity_scheme: reforge_schema::IDENTITY_SCHEME.into(),
            scope_digest: "scope7-test".into(),
            analyses: BTreeMap::from([(
                ANALYSIS_CODEBASE.into(),
                AnalysisProvenance {
                    config_digest: "cfg7-codebase".into(),
                    policy_digest: "pol7-codebase".into(),
                },
            )]),
            rules: rule_ids
                .into_iter()
                .map(|r| {
                    (
                        r.to_owned(),
                        RuleProvenance {
                            semantic_version: "1.0.0".into(),
                            evaluation_digest: format!("eval7-{r}"),
                        },
                    )
                })
                .collect(),
        };
        Report::new(ReportInput {
            producer: Producer {
                name: "reforge.analyze".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                revision: None,
            },
            target: Target {
                root: "/workspace".into(),
                workspace_identity: workspace_identity.into(),
                source_revision: None,
            },
            provenance,
            suppression: SuppressionSummary::default(),
            coverage,
            issues,
        })
    }

    fn sym_detection(
        kind: Rule,
        name: &str,
        line: usize,
        metric: DetectedMeasurement,
        anchor: Option<&str>,
    ) -> DetectedEvidence {
        let mut ev = DetectedEvidence::from(DetectedEvidenceInput::with_subject(
            kind,
            crate::model::DetectedSubject::symbol("function", name, Some("arity:0".into())),
            "src/lib.rs",
            Some(line),
            "evidence",
            vec![metric],
        ));
        if let Some(a) = anchor {
            ev.semantic_anchor = a.into();
        }
        ev
    }

    #[test]
    fn aggregation_merges_same_family_promotes_policy_separates_families_and_projects_root() {
        let loc = |v| DetectedMeasurement::threshold(MetricId::FunctionLoc, v, 80, "lines");
        let cmp =
            |v| DetectedMeasurement::threshold(MetricId::FunctionComplexity, v, 15, "branches");
        let long = sym_detection(Rule::LongFunction, "sample", 10, loc(90), None);
        let complex = sym_detection(Rule::ComplexFunction, "sample", 10, cmp(16), None);
        let advisory = aggregate_issues(&[&complex, &long], &Config::defaults());
        assert_eq!(advisory.len(), 1);
        assert_eq!(
            advisory[0].guidance,
            IssueFamily::FunctionReadability.guidance()
        );

        let mut cfg = Config::defaults();
        cfg.rules.insert_enforced(Rule::LongFunction);
        cfg.rules.insert_enabled(Rule::ComplexFunction);
        let policy = aggregate_issues(&[&complex, &long], &cfg);
        assert_eq!(
            (policy.len(), policy[0].kind, policy[0].evidence.len()),
            (1, reforge_schema::IssueKind::Policy, 2)
        );
        test_report("rw5-policy-merge", policy).validate().unwrap();

        let large_type = sym_detection(
            Rule::LargeType,
            "Service",
            1,
            DetectedMeasurement::threshold(MetricId::TypeLoc, 700, 600, "lines"),
            None,
        );
        let same_subj_fn = sym_detection(Rule::LongFunction, "Service", 1, loc(300), None);
        assert_eq!(
            aggregate_issues(&[&large_type, &same_subj_fn], &Config::defaults()).len(),
            2
        );

        let file_det = DetectedEvidence {
            semantic_anchor: "file:src/big.rs".into(),
            kind: Rule::LargeFile,
            subject: crate::model::DetectedSubject::File,
            language: "rust".into(),
            path: "src/big.rs".into(),
            line: None,
            metrics: vec![DetectedMeasurement::threshold(
                MetricId::FileLoc,
                1300,
                1200,
                "lines",
            )],
            message: "large file".into(),
            related_locations: Vec::new(),
        };
        let file_issues = aggregate_issues(&[&file_det], &Config::defaults());
        let expected_subject = Subject::File {
            entity: EntityRef::new("file:src/big.rs", "src/big.rs", None),
        };
        assert_eq!(file_issues[0].subject, expected_subject);
        assert_eq!(
            file_issues[0].id,
            issue_id(&file_issues[0].family, &expected_subject)
        );
        let report = test_report("rw5-file-subject", file_issues);
        report.validate().unwrap();
        let round_trip: Report =
            serde_json::from_value(serde_json::to_value(&report).unwrap()).unwrap();
        round_trip.validate().unwrap();
    }

    #[test]
    fn fixing_first_anonymous_arrow_preserves_second_arrows_issue_id() {
        let loc = |v| DetectedMeasurement::threshold(MetricId::FunctionLoc, v, 80, "lines");
        let a1 = sym_detection(
            Rule::LongFunction,
            "<anonymous>",
            10,
            loc(95),
            Some("ts:fn:app.ts::<anonymous>#1"),
        );
        let a2 = sym_detection(
            Rule::LongFunction,
            "<anonymous>",
            120,
            loc(105),
            Some("ts:fn:app.ts::<anonymous>#2"),
        );
        let both = aggregate_issues(&[&a2, &a1], &Config::defaults());
        let only_two = aggregate_issues(&[&a2], &Config::defaults());
        assert_eq!((both.len(), only_two.len()), (2, 1));
        assert!(both.iter().any(|i| i.id == only_two[0].id));

        let root = std::env::temp_dir().join(format!("reforge-anon-stable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let long_body = "  const v = x + 1;\n".repeat(10);
        let config = Config::parse_toml(
            "version = 2\n[rules]\nenable = [\"reforge.codebase.long_function\"]\n[codebase]\nmax-function-lines = 5\n",
        )
        .unwrap();
        let run_once = |src: &str| {
            std::fs::write(root.join("app.ts"), src).unwrap();
            analyze(&AnalyzeOptions {
                root: root.clone(),
                config: config.clone(),
                reproducible: true,
                metrics_output: None,
                diagnostics_output: None,
            })
            .unwrap()
        };
        let before = run_once(&format!(
            "const f = [(x: number) => {{\n{long_body}return x;\n}}, (x: number) => {{\n{long_body}return x;\n}}];\n"
        ));
        let after = run_once(&format!(
            "const f = [(x: number) => x, (x: number) => {{\n{long_body}return x;\n}}];\n"
        ));
        assert_eq!((before.issues.len(), after.issues.len()), (2, 1));
        assert!(before.issues.iter().any(|i| i.id == after.issues[0].id));
        let _ = std::fs::remove_dir_all(root);
    }
}
