use std::collections::BTreeMap;

use reforge_schema::{
    CoverageLimitation, CoverageStatus, EntityRef, IssueInput, IssueKind, Location, Measurement,
    ThresholdComparison,
};

use super::*;
use crate::check::git_diff::{ChangedFile, DiffScope, DiffSource, LineRange};
use crate::test_support::TestGitRepo;
use crate::tests::test_report;

fn changed_file(path: &str, net_lines: isize, ranges: &[(usize, usize)]) -> ChangedFile {
    ChangedFile {
        path: path.into(),
        renamed_from: None,
        renamed_from_outside_scan: None,
        is_new: false,
        is_deleted: false,
        net_lines,
        ranges: ranges
            .iter()
            .map(|&(start, end)| LineRange { start, end })
            .collect(),
        added_lines: Vec::new(),
        removed_lines: Vec::new(),
        has_hunk_data: true,
    }
}

fn make_scope(entries: Vec<ChangedFile>) -> DiffScope {
    DiffScope::for_test_files(
        entries
            .into_iter()
            .map(|f| (f.path.clone(), f))
            .collect::<BTreeMap<_, _>>(),
    )
}

fn ev_at(rule: &str, id: &str, msg: &str, path: &str, line: usize, sym: Option<&str>) -> Evidence {
    let mut ev = Evidence::new(rule, id, msg);
    ev.locations.push(Location {
        path: path.into(),
        line: Some(line),
        symbol: sym.map(Into::into),
    });
    ev
}

fn make_issue(subject: Subject, family: &str, evidence: Vec<Evidence>) -> Issue {
    Issue::new(IssueInput {
        kind: IssueKind::Advisory,
        analysis: "codebase".into(),
        family: family.into(),
        subject,
        title: "Issue".into(),
        guidance: "Fix".into(),
        evidence,
    })
}

#[test]
fn large_file_ratchet_and_per_evidence_filtering_without_span_inflation() {
    let mut old_type = ev_at(
        "reforge.codebase.large_type",
        "t",
        "old type",
        "src/app.py",
        10,
        Some("Old"),
    );
    old_type.measurements.push(Measurement {
        name: "type.loc".into(),
        value: 400.0,
        threshold: Some(300.0),
        comparison: Some(ThresholdComparison::Gt),
        unit: "lines".into(),
    });
    let issue = make_issue(
        Subject::File {
            entity: EntityRef::new("file", "src/app.py", None),
        },
        "reforge.codebase.responsibility_decomposition",
        vec![
            ev_at(
                "reforge.codebase.large_file",
                "lg",
                "large",
                "src/app.py",
                1,
                None,
            ),
            old_type,
            ev_at(
                "reforge.codebase.anti_gaming",
                "ag50",
                "waiver 50",
                "src/app.py",
                50,
                None,
            ),
            ev_at(
                "reforge.codebase.anti_gaming",
                "ag500",
                "waiver 500",
                "src/app.py",
                500,
                None,
            ),
        ],
    );

    let report = test_report(vec![issue.clone()]);
    let cache = ParsedSourceCache::default();
    let shrinking = make_scope(vec![changed_file("src/app.py", -5, &[(500, 502)])]);
    let filtered = filter_report(&report, &shrinking, None, Path::new("."), &cache).unwrap();
    let emitted: Vec<&str> = filtered.matched[0]
        .evidence
        .iter()
        .map(|e| e.message.as_str())
        .collect();
    assert_eq!(emitted, vec!["waiver 500"]);

    let growing = make_scope(vec![changed_file("src/app.py", 25, &[(500, 525)])]);
    let grown = filter_report(&report, &growing, None, Path::new("."), &cache).unwrap();
    assert!(
        grown.matched[0]
            .evidence
            .iter()
            .any(|e| e.rule == "reforge.codebase.large_file")
    );
}

#[test]
fn symbol_span_inference_catches_body_edits_and_propagates_read_errors() {
    let root = TestGitRepo::temp_dir("filter-span");
    std::fs::create_dir_all(root.join("src")).unwrap();
    let mut rs = String::from("pub fn process(x: i32) -> i32 {\n");
    for i in 0..30 {
        rs.push_str(&format!("    let v{i} = x + {i};\n"));
    }
    rs.push_str("    if x > 0 { return 1; }\n    0\n}\npub fn other() -> i32 { 1 }\n");
    std::fs::write(root.join("src/lib.rs"), rs).unwrap();

    let issue = make_issue(
        Subject::Symbol {
            entity: EntityRef::new("symbol", "src/lib.rs", Some("process".into())),
        },
        "function_readability",
        vec![ev_at(
            "reforge.codebase.complex_function",
            "c",
            "complex",
            "src/lib.rs",
            1,
            Some("process"),
        )],
    );
    let cache = ParsedSourceCache::default();
    assert!(
        match_issue_diff_semantics(
            &issue,
            &make_scope(vec![changed_file("src/lib.rs", 1, &[(32, 32)])]),
            &root,
            &cache
        )
        .unwrap()
        .is_some()
    );
    assert!(
        match_issue_diff_semantics(
            &issue,
            &make_scope(vec![changed_file("src/lib.rs", 1, &[(42, 42)])]),
            &root,
            &cache
        )
        .unwrap()
        .is_none()
    );

    let report = test_report(vec![issue]);
    let bad_scope = DiffScope::for_test(
        "staged",
        DiffSource::Staged {
            git_root: root.clone(),
            has_head: true,
        },
        Some(root.clone()),
        BTreeMap::from([(
            "src/lib.rs".into(),
            changed_file("src/lib.rs", 1, &[(10, 10)]),
        )]),
    );
    assert!(
        filter_report(
            &report,
            &bad_scope,
            None,
            &root,
            &ParsedSourceCache::default()
        )
        .is_err()
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn baseline_updated_evidence_and_comparability_unknowns() {
    let old_ev = ev_at(
        "reforge.codebase.anti_gaming",
        "old",
        "preexisting",
        "src/app.py",
        10,
        None,
    );
    let new_ev = ev_at(
        "reforge.codebase.anti_gaming",
        "new",
        "added",
        "src/app.py",
        40,
        None,
    );
    let subj = Subject::File {
        entity: EntityRef::new("file", "src/app.py", None),
    };
    let baseline = test_report(vec![make_issue(
        subj.clone(),
        "reforge.codebase.anti_gaming",
        vec![old_ev.clone()],
    )]);
    let mut current = test_report(vec![make_issue(
        subj,
        "reforge.codebase.anti_gaming",
        vec![old_ev, new_ev],
    )]);
    current.baseline_comparison = Some(current.compare_to(&baseline).unwrap());

    let cache = ParsedSourceCache::default();
    let scope = make_scope(vec![changed_file("src/app.py", 1, &[(40, 40)])]);
    let filtered =
        filter_report(&current, &scope, Some(&baseline), Path::new("."), &cache).unwrap();
    assert_eq!(
        filtered.matched[0]
            .evidence
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>(),
        vec!["added"]
    );

    let mut degraded = baseline.clone();
    let cov = degraded.coverage.get_mut("codebase").unwrap();
    cov.status = CoverageStatus::Partial;
    cov.limitations.push(CoverageLimitation {
        code: "parse_failure".into(),
        count: 1,
        message: "err".into(),
    });
    let deg_out = filter_report(
        &degraded,
        &DiffScope::default(),
        Some(&baseline),
        Path::new("."),
        &cache,
    )
    .unwrap();
    assert_eq!(
        deg_out.unknown_baseline,
        vec![UnknownBaselineEntry {
            issue_id: "coverage:codebase".into(),
            reason: "coverage_changed".into()
        }]
    );
}
