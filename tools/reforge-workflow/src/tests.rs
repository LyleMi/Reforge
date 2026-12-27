use std::collections::BTreeMap;
use std::path::Path;

use reforge_schema::{
    AnalysisCoverage, CoverageObservation, CoverageStatus, EntityRef, Evidence, Issue, IssueInput,
    IssueKind, Producer, Report, ReportInput, RuleActivation, RuleExecution, Subject,
    SuppressionSummary, Target, default_provenance,
};

use super::*;

#[test]
fn rejects_path_escape() {
    assert!(normalize_write_path("../outside").is_err());
    assert!(normalize_write_path("/absolute").is_err());
}

#[test]
fn write_set_accepts_files_and_children() {
    assert!(path_allowed("src/lib.rs", "src"));
    assert!(!path_allowed("src-old/lib.rs", "src"));
}

#[test]
fn workflow_guide_names_the_current_artifact_schema() {
    let guide = include_str!("../../../docs/agent-workflows.md");
    assert!(guide.contains(&format!("Artifact v{SCHEMA_VERSION}")));
}

fn report(workspace: &str, message: &str, status: CoverageStatus) -> Report {
    let issue = Issue::new(IssueInput {
        kind: IssueKind::Advisory,
        analysis: "codebase".into(),
        family: "reforge.codebase.large_file".into(),
        subject: Subject::File {
            entity: EntityRef::new("file", "src/lib.rs", None),
        },
        title: "Large file".into(),
        guidance: "Split it".into(),
        evidence: vec![Evidence::new(
            "reforge.codebase.large_file",
            "src/lib.rs",
            message,
        )],
    });
    let coverage = BTreeMap::from([(
        "codebase".into(),
        AnalysisCoverage {
            status,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules: BTreeMap::new(),
            limitations: Vec::new(),
        },
    )]);
    let issues = vec![issue];
    Report::new(ReportInput {
        producer: Producer {
            name: "reforge.analyze".into(),
            version: "test".into(),
            revision: None,
        },
        target: Target {
            root: "/tmp/work".into(),
            workspace_identity: workspace.into(),
            source_revision: Some("revision".into()),
        },
        provenance: default_provenance(&coverage, &issues),
        suppression: SuppressionSummary::default(),
        coverage,
        issues,
    })
}

fn observed_report(workspace: &Path, with_issue: bool) -> Report {
    let issues = if with_issue {
        vec![Issue::new(IssueInput {
            kind: IssueKind::Advisory,
            analysis: "codebase".into(),
            family: "reforge.codebase.large_file".into(),
            subject: Subject::File {
                entity: EntityRef::new("file", "src/lib.rs", None),
            },
            title: "Large file".into(),
            guidance: "Split it".into(),
            evidence: vec![Evidence::new(
                "reforge.codebase.large_file",
                "src/lib.rs",
                "large",
            )],
        })]
    } else {
        Vec::new()
    };
    let coverage = BTreeMap::from([(
        "codebase".into(),
        AnalysisCoverage {
            status: CoverageStatus::Observed,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules: BTreeMap::from([(
                "reforge.codebase.large_file".into(),
                RuleExecution {
                    status: CoverageStatus::Observed,
                    maturity: "preview".into(),
                    enabled_source: RuleActivation::Enable,
                    observations: vec![CoverageObservation {
                        name: "files".into(),
                        count: 1,
                        unit: "file".into(),
                    }],
                    limitations: Vec::new(),
                },
            )]),
            limitations: Vec::new(),
        },
    )]);
    Report::new(ReportInput {
        producer: Producer {
            name: "reforge.analyze".into(),
            version: "test".into(),
            revision: None,
        },
        target: Target {
            root: workspace.to_string_lossy().into_owned(),
            workspace_identity: "rw5-verify-exit".into(),
            source_revision: Some("rev1".into()),
        },
        provenance: default_provenance(&coverage, &issues),
        suppression: SuppressionSummary::default(),
        coverage,
        issues,
    })
}

fn setup_applied_run(base: &Path, workspace: &Path, run_dir: &Path, with_passing_test: bool) {
    let initial_report_path = base.join("initial.json");
    let initial_report = observed_report(workspace, true);
    let issue_id = initial_report.issues[0].id.clone();
    write_json(&initial_report_path, &initial_report).unwrap();
    start(StartArgs {
        reports: vec![initial_report_path],
        goal: "fix large file".into(),
        run: run_dir.to_path_buf(),
    })
    .unwrap();
    let plan_path = base.join("plan.json");
    write_json(
        &plan_path,
        &PlanArtifact {
            artifact_schema_version: SCHEMA_VERSION,
            goal: "fix large file".into(),
            selected_issue_ids: vec![issue_id.clone()],
            notes: vec![],
            changes: vec![PlannedChange {
                description: "split".into(),
                issue_ids: vec![issue_id],
                paths: vec!["src/lib.rs".into()],
            }],
            write_set: vec!["src/lib.rs".into()],
            required_checks: vec![RequiredCheck {
                kind: CheckKind::Test,
                description: "tests".into(),
            }],
        },
    )
    .unwrap();
    import_plan(PlanArgs {
        artifact: plan_path,
        run: run_dir.to_path_buf(),
    })
    .unwrap();
    approve(RunArgs {
        run: run_dir.to_path_buf(),
    })
    .unwrap();
    mark_applied(RunArgs {
        run: run_dir.to_path_buf(),
    })
    .unwrap();
    if with_passing_test {
        write_json(
            &run_dir.join("checks.json"),
            &ChecksArtifact {
                artifact_schema_version: SCHEMA_VERSION,
                checks: vec![CheckResult {
                    kind: CheckKind::Test,
                    command: vec!["cargo".into(), "test".into()],
                    success: true,
                    exit_code: Some(0),
                    timed_out: false,
                    duration_ms: 1,
                    stdout: String::new(),
                    stderr: String::new(),
                }],
            },
        )
        .unwrap();
    }
}

#[test]
fn coverage_downgrade_fails_verification() {
    let initial = report("rw5-one", "before", CoverageStatus::Observed);
    let fresh = report("rw5-one", "before", CoverageStatus::Partial);
    let plan = PlanArtifact {
        artifact_schema_version: SCHEMA_VERSION,
        goal: "goal".into(),
        selected_issue_ids: vec![initial.issues[0].id.clone()],
        notes: vec![],
        changes: vec![],
        write_set: vec!["src/lib.rs".into()],
        required_checks: vec![RequiredCheck {
            kind: CheckKind::Test,
            description: String::new(),
        }],
    };
    let mut failed = Vec::new();
    let mut needs_input = Vec::new();
    verification::evaluate_coverage(&[initial], &[fresh], &plan, &mut failed, &mut needs_input);
    assert!(failed.iter().any(|reason| reason.contains("degraded")));
}

#[test]
fn duplicate_issue_content_must_match() {
    let root = std::env::temp_dir().join(format!("reforge-workflow-merge-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let first = root.join("first.json");
    let second = root.join("second.json");
    write_json(
        &first,
        &report("rw5-one", "first", CoverageStatus::Observed),
    )
    .unwrap();
    write_json(
        &second,
        &report("rw5-one", "conflict", CoverageStatus::Observed),
    )
    .unwrap();
    assert!(load_and_merge(&[first, second]).is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn combined_analyze_coverage_is_consumed_as_one_producer() {
    let mut initial = report("rw5-one", "before", CoverageStatus::Observed);
    initial.coverage.insert(
        "dataflow".into(),
        AnalysisCoverage {
            status: CoverageStatus::Partial,
            scanned_files: 3,
            languages: BTreeMap::new(),
            rules: BTreeMap::new(),
            limitations: Vec::new(),
        },
    );
    let fresh = initial.clone();
    let plan = PlanArtifact {
        artifact_schema_version: SCHEMA_VERSION,
        goal: "goal".into(),
        selected_issue_ids: vec![initial.issues[0].id.clone()],
        notes: vec![],
        changes: vec![],
        write_set: vec!["src/lib.rs".into()],
        required_checks: vec![RequiredCheck {
            kind: CheckKind::Test,
            description: String::new(),
        }],
    };
    let mut failed = Vec::new();
    let mut needs_input = Vec::new();
    verification::evaluate_coverage(&[initial], &[fresh], &plan, &mut failed, &mut needs_input);
    assert!(failed.is_empty());
    assert!(needs_input.is_empty());
}

#[test]
fn verify_returns_error_on_failed_and_needs_input_and_ok_on_pass() {
    let base = std::env::temp_dir().join(format!(
        "reforge-workflow-verify-exit-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let workspace = base.join("ws");
    std::fs::create_dir_all(workspace.join("src")).unwrap();
    std::fs::write(workspace.join("src/lib.rs"), "pub fn a() {}\n").unwrap();

    let run_failed = base.join("run-failed");
    setup_applied_run(&base, &workspace, &run_failed, true);
    let remaining_report = base.join("remaining.json");
    write_json(&remaining_report, &observed_report(&workspace, true)).unwrap();
    let err = verify(VerifyArgs {
        reports: vec![remaining_report],
        run: run_failed.clone(),
    })
    .unwrap_err();
    assert!(err.to_string().contains("verification failed"));
    let recorded: VerificationArtifact = read_json(&run_failed.join("verification.json")).unwrap();
    assert_eq!(recorded.outcome, VerificationOutcome::Failed);

    let run_needs_input = base.join("run-needs-input");
    setup_applied_run(&base, &workspace, &run_needs_input, false);
    let clean_report = base.join("clean.json");
    write_json(&clean_report, &observed_report(&workspace, false)).unwrap();
    let err = verify(VerifyArgs {
        reports: vec![clean_report.clone()],
        run: run_needs_input.clone(),
    })
    .unwrap_err();
    assert!(err.to_string().contains("verification needs input"));
    let recorded: VerificationArtifact =
        read_json(&run_needs_input.join("verification.json")).unwrap();
    assert_eq!(recorded.outcome, VerificationOutcome::NeedsInput);

    let run_pass = base.join("run-pass");
    setup_applied_run(&base, &workspace, &run_pass, true);
    verify(VerifyArgs {
        reports: vec![clean_report],
        run: run_pass.clone(),
    })
    .unwrap();
    let recorded: VerificationArtifact = read_json(&run_pass.join("verification.json")).unwrap();
    assert_eq!(recorded.outcome, VerificationOutcome::Pass);

    std::fs::remove_dir_all(base).unwrap();
}
