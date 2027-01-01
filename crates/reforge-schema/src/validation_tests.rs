use std::collections::BTreeMap;

use crate::{
    AnalysisCoverage, AnalysisProvenance, BaselineComparison, BaselineEntry, BaselineState,
    CapabilityReceipt, CoverageLimitation, CoverageStatus, EntityRef, Evidence, Issue, IssueInput,
    IssueKind, LanguageCoverage, Location, Measurement, Producer, Report, ReportInput,
    RuleActivation, RuleExecution, RuleMaturity, RuleProvenance, Subject, SuppressionSummary,
    Target, ThresholdComparison, canonical_path, content_fingerprint, default_provenance,
};
use BaselineState::{Absent, New, Unchanged, Unknown};
use CoverageStatus::{NotApplicable, Observed, Partial, Unsupported};
use RuleActivation::{Disabled, Enable};
use ThresholdComparison::{Gt, Gte, Lt};

const LF: &str = "reforge.codebase.large_file";
type Mutate = fn(&mut Report);

fn lim(code: &str, count: usize, msg: &str) -> CoverageLimitation {
    CoverageLimitation {
        code: code.into(),
        count,
        message: msg.into(),
    }
}

fn lims(code: &str, count: usize) -> Vec<CoverageLimitation> {
    vec![lim(code, count, "lim")]
}

fn cap(status: CoverageStatus, limitations: Vec<CoverageLimitation>) -> CapabilityReceipt {
    CapabilityReceipt {
        status,
        limitations,
    }
}

fn lang(
    status: CoverageStatus,
    caps: Vec<(&str, CapabilityReceipt)>,
    limitations: Vec<CoverageLimitation>,
) -> LanguageCoverage {
    LanguageCoverage {
        status,
        files: 2,
        functions: 2,
        capabilities: caps.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        limitations,
    }
}

fn rule(
    status: CoverageStatus,
    enabled: RuleActivation,
    limitations: Vec<CoverageLimitation>,
) -> RuleExecution {
    RuleExecution {
        status,
        maturity: RuleMaturity::Preview,
        enabled_source: enabled,
        observations: Vec::new(),
        limitations,
    }
}

fn obs_rule() -> RuleExecution {
    rule(Observed, Enable, vec![])
}

fn cov_mut(r: &mut Report) -> &mut AnalysisCoverage {
    r.coverage.get_mut("codebase").unwrap()
}

fn rule_mut<'a>(r: &'a mut Report, k: &str) -> &'a mut RuleExecution {
    cov_mut(r).rules.get_mut(k).unwrap()
}

fn lang_mut<'a>(r: &'a mut Report, a: &str, l: &str) -> &'a mut LanguageCoverage {
    r.coverage.get_mut(a).unwrap().languages.get_mut(l).unwrap()
}

fn cap_mut<'a>(r: &'a mut Report, l: &str, c: &str) -> &'a mut CapabilityReceipt {
    lang_mut(r, "codebase", l).capabilities.get_mut(c).unwrap()
}

fn ev0(r: &mut Report) -> &mut Evidence {
    &mut r.issues[0].evidence[0]
}

fn set_baseline(r: &mut Report, entries: Vec<(String, BaselineEntry)>) {
    r.baseline_comparison = Some(BaselineComparison {
        issues: entries.into_iter().collect(),
    });
}

fn set_subj(r: &mut Report, subject: Subject) {
    r.issues[0].subject = subject;
    r.issues[0].id = crate::issue_id(&r.issues[0].family, &r.issues[0].subject);
}

fn loc(path: &str, line: Option<usize>, sym: Option<&str>) -> Location {
    Location {
        path: path.into(),
        line,
        symbol: sym.map(str::to_owned),
    }
}

fn meas(
    name: &str,
    value: f64,
    threshold: Option<f64>,
    comparison: Option<ThresholdComparison>,
    unit: &str,
) -> Measurement {
    Measurement {
        name: name.into(),
        value,
        threshold,
        comparison,
        unit: unit.into(),
    }
}

fn ent(state: BaselineState, reason: Option<&str>) -> BaselineEntry {
    BaselineEntry {
        state,
        reason: reason.map(str::to_owned),
    }
}

fn err_has(report: &Report, expected: &str) {
    let err = report.validate().unwrap_err().to_string();
    assert!(err.contains(expected), "{expected} not in: {err}");
}

fn ev_fp(ev: Evidence) -> String {
    single_issue_report(vec![ev]).issues[0]
        .content_fingerprint
        .clone()
}

fn single_issue_report(evidence: Vec<Evidence>) -> Report {
    let mut rules = BTreeMap::new();
    for item in &evidence {
        rules.entry(item.rule.clone()).or_insert_with(obs_rule);
    }
    let coverage = BTreeMap::from([(
        "codebase".into(),
        AnalysisCoverage {
            status: Observed,
            scanned_files: 1,
            languages: BTreeMap::new(),
            rules,
            limitations: Vec::new(),
        },
    )]);
    let issues = vec![Issue::new(IssueInput {
        kind: IssueKind::Advisory,
        analysis: "codebase".into(),
        family: LF.into(),
        subject: Subject::File {
            entity: EntityRef::new("file", "./src\\lib.rs", None),
        },
        title: "Large file: src/lib.rs".into(),
        guidance: "Split cohesive responsibilities.".into(),
        evidence,
    })];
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
    single_issue_report(vec![Evidence::new(LF, "src/lib.rs", "large file")])
}

#[test]
fn canonical_path_normalizes_relative_absolute_windows_unc_and_verbatim_paths() {
    for (input, expected) in [
        (".", "."),
        ("./src\\lib.rs", "src/lib.rs"),
        ("a/../../foo", "../foo"),
        ("/abs/../path", "/path"),
        (r"C:\repo\a\..\b.rs", "C:/repo/b.rs"),
        (r"\\server\share\a\..\b.rs", "//server/share/b.rs"),
        (r"\\?\C:\a\..\b.rs", "C:/b.rs"),
        (r"\\?\C:", "//?/C:"),
        (r"\\?\unc\server\share\a\..\b.rs", "//server/share/b.rs"),
        (r"\\?\UNC\?\share\a.rs", "//?/UNC/?/share/a.rs"),
        (r"\\.\pipe\a\..\b", "//./pipe/b"),
        (r"\\server", "//server/"),
        ("//?/😀/a.rs", "//?/😀/a.rs"),
    ] {
        let actual = canonical_path(input);
        assert_eq!(actual, expected, "input: {input}");
        assert_eq!(canonical_path(&actual), actual, "idempotence: {actual}");
    }
}

#[test]
fn content_fingerprint_is_line_and_order_independent_and_tracks_semantics() {
    let mut ev = Evidence::new(LF, "src/lib.rs", "msg");
    ev.locations = vec![
        loc("src/lib.rs", Some(10), Some("a")),
        loc("src/o.rs", Some(20), Some("b")),
    ];
    ev.measurements = vec![meas("file.loc", 700.0, Some(600.0), Some(Gt), "lines")];

    let mut shifted = ev.clone();
    shifted.locations[0].line = Some(99);
    shifted.locations.reverse();
    let fp = ev_fp(ev.clone());
    assert_eq!(fp, ev_fp(shifted));

    let mut diff = ev.clone();
    diff.message = "changed".into();
    assert_ne!(fp, ev_fp(diff));
    let mut diff = ev.clone();
    diff.rule = "reforge.codebase.long_fn".into();
    assert_ne!(fp, ev_fp(diff));

    let cmp_fps: std::collections::BTreeSet<String> = [Some(Gt), Some(Gte), Some(Lt), None]
        .into_iter()
        .map(|cmp| {
            let mut copy = ev.clone();
            copy.measurements[0].comparison = cmp;
            ev_fp(copy)
        })
        .collect();
    assert_eq!(cmp_fps.len(), 4);

    let make_tie = |path, val| {
        let mut e = Evidence::new(LF, "same", "same");
        e.locations.push(loc(path, Some(1), None));
        e.measurements.push(meas("loc", val, None, None, "lines"));
        e
    };
    let (a, b) = (make_tie("src/a.rs", 100.0), make_tie("src/b.rs", 200.0));
    let mut i1 = single_issue_report(vec![a.clone(), b.clone()])
        .issues
        .remove(0);
    let mut i2 = i1.clone();
    i2.evidence = vec![b, a];
    let tie_fp = content_fingerprint(&i1);
    assert_eq!(tie_fp, content_fingerprint(&i2));
    i1.evidence[1].locations[0].path = "src/c.rs".into();
    assert_ne!(tie_fp, content_fingerprint(&i1));
}

#[test]
fn fingerprint_and_identity_avoid_delimiter_collisions_and_normalize_negative_zero() {
    let with_loc = |path, sym| {
        let mut ev = Evidence::new(LF, "a", "m");
        ev.locations.push(loc(path, Some(1), Some(sym)));
        ev_fp(ev)
    };
    let with_meas = |name, val, unit| {
        let mut ev = Evidence::new(LF, "a", "m");
        ev.measurements.push(meas(name, val, None, None, unit));
        ev_fp(ev)
    };
    assert_ne!(with_loc("a:b", "c"), with_loc("a", "b:c"));
    assert_ne!(with_meas("a:1", 2.0, "u"), with_meas("a", 1.0, "2:u"));
    assert_ne!(
        EntityRef::new("a:b", "c", None).identity(),
        EntityRef::new("a", "b:c", None).identity()
    );
    let g1 = Subject::Group {
        members: vec![EntityRef::new("k|x", "a.rs", None)],
    };
    let g2 = Subject::Group {
        members: vec![
            EntityRef::new("k", "a.rs", None),
            EntityRef::new("x", "a.rs", None),
        ],
    };
    assert_ne!(
        crate::issue_id("reforge.codebase.dup", &g1),
        crate::issue_id("reforge.codebase.dup", &g2)
    );

    let neg = meas("delta", -0.0, Some(-0.0), Some(Gt), "u");
    let pos = meas("delta", 0.0, Some(0.0), Some(Gt), "u");
    assert_eq!(neg.cmp_canonical(&pos), std::cmp::Ordering::Equal);
    let mut e1 = Evidence::new(LF, "src/lib.rs", "large");
    e1.measurements.push(neg);
    e1.locations = vec![
        loc("./src\\b.rs", Some(10), Some("b")),
        loc("src/a.rs", Some(5), None),
    ];
    let mut e2 = Evidence::new(LF, "src/lib.rs", "large");
    e2.measurements.push(pos);
    e2.locations = vec![
        loc("src/a.rs", Some(99), None),
        loc("src/b.rs", Some(120), Some("b")),
    ];
    assert!(e1.is_canonically_equivalent(&e2));
    assert_eq!(ev_fp(e1), ev_fp(e2));
}

#[test]
fn validates_measurements_locations_and_entity_canonicalization() {
    for (val, thr, cmp, expected) in [
        (f64::NAN, None, None, "non-finite"),
        (10.0, Some(f64::INFINITY), None, "non-finite"),
        (700.0, None, Some(Gt), "comparison without a threshold"),
        (700.0, Some(600.0), None, "threshold without a comparison"),
    ] {
        let mut ev = Evidence::new(LF, "src/lib.rs", "large");
        ev.measurements
            .push(meas("file.loc", val, thr, cmp, "lines"));
        err_has(&single_issue_report(vec![ev]), expected);
    }

    let mut ev = Evidence::new(LF, "src/lib.rs", "large");
    ev.locations = vec![
        loc("./src\\lib.rs", Some(1), Some("   ")),
        loc("C:/repo/src/lib.rs", Some(1), None),
        loc("//server/share/src/lib.rs", Some(1), None),
        loc("src/a:b.rs", Some(1), None),
    ];
    let report = single_issue_report(vec![ev]);
    assert_eq!(report.issues[0].evidence[0].locations[0].path, "src/lib.rs");
    assert_eq!(report.issues[0].evidence[0].locations[0].symbol, None);
    report.validate().unwrap();

    for bad_path in ["", "./src\\lib.rs", "C:foo/bar.rs"] {
        let mut bad = large_file_report();
        bad.issues[0].evidence[0]
            .locations
            .push(loc(bad_path, Some(1), None));
        bad.issues[0].content_fingerprint = content_fingerprint(&bad.issues[0]);
        err_has(&bad, "evidence location path");
    }

    let group = Subject::Group {
        members: vec![
            EntityRef {
                key: "k".into(),
                path: "./src\\a.rs".into(),
                symbol: Some("  ".into()),
            },
            EntityRef {
                key: "k".into(),
                path: "src/a.rs".into(),
                symbol: None,
            },
        ],
    }
    .canonicalized();
    let Subject::Group { members } = group else {
        panic!("expected group");
    };
    assert_eq!(members, vec![EntityRef::new("k", "src/a.rs", None)]);
}

#[test]
fn validates_evidence_rules_strict_hex_ids_and_status_ordering() {
    let cases: [(&str, Mutate); 4] = [
        ("absent from coverage", |r| cov_mut(r).rules.clear()),
        ("disabled in coverage", |r| {
            rule_mut(r, LF).enabled_source = Disabled
        }),
        ("unsupported coverage", |r| {
            rule_mut(r, LF).status = Unsupported
        }),
        ("not_applicable coverage", |r| {
            rule_mut(r, LF).status = NotApplicable
        }),
    ];
    for (expected, mutate) in cases {
        let mut r = large_file_report();
        mutate(&mut r);
        err_has(&r, expected);
    }
    assert!(Unsupported < NotApplicable && NotApplicable < Partial && Partial < Observed);

    for bad_hex in ["ABCDEF0123456789abcd", "0123456789abcdef"] {
        let mut bad_ev = large_file_report();
        bad_ev.issues[0].evidence[0].id = format!("re7-{bad_hex}");
        bad_ev.issues[0].content_fingerprint = content_fingerprint(&bad_ev.issues[0]);
        err_has(&bad_ev, "valid schema 28 evidence ID");

        let mut bad_issue = large_file_report();
        bad_issue.issues[0].id = format!("ri7-{bad_hex}");
        err_has(&bad_issue, "valid schema 28 issue ID");

        let mut bad_base = large_file_report();
        let pid = bad_base.issues[0].id.clone();
        set_baseline(
            &mut bad_base,
            vec![
                (pid, ent(Unchanged, None)),
                (format!("ri7-{bad_hex}"), ent(Absent, None)),
            ],
        );
        err_has(&bad_base, "valid schema 28 issue ID");
    }
}

#[test]
fn coverage_downgrade_and_updated_issue_saturate_counts_and_check_baseline_rules() {
    let mut base = large_file_report();
    let cov = cov_mut(&mut base);
    cov.status = Partial;
    cov.limitations = lims("unresolved_dep", 2);
    cov.languages.insert(
        "rust".into(),
        lang(
            Partial,
            vec![
                ("calls", cap(Observed, vec![])),
                ("imp", cap(Partial, lims("unresolved_imp", 1))),
            ],
            lims("parse_failure", 1),
        ),
    );
    assert!(base.coverage_downgrades(&base).is_empty());

    let regressions: [Mutate; 3] = [
        |r| cap_mut(r, "rust", "calls").status = Partial,
        |r| cap_mut(r, "rust", "imp").limitations[0].count = 3,
        |r| cov_mut(r).limitations[0].count = 5,
    ];
    for mutate in regressions {
        let mut reg = base.clone();
        mutate(&mut reg);
        assert_eq!(reg.coverage_downgrades(&base), ["codebase"]);
    }
    let mut improved = base.clone();
    cov_mut(&mut improved).limitations[0].count = 1;
    assert!(improved.coverage_downgrades(&base).is_empty());

    let ev_a = Evidence::new("reforge.codebase.long_fn", "fn:a", "long");
    let ev_b = Evidence::new("reforge.codebase.complex_fn", "fn:a", "complex");
    let base_multi = single_issue_report(vec![ev_a.clone(), ev_b]);
    let mut cur = single_issue_report(vec![ev_a]);
    let rule_p = rule(Partial, Enable, lims("parse_failure", 1));
    cov_mut(&mut cur)
        .rules
        .insert("reforge.codebase.complex_fn".into(), rule_p);
    cur.provenance = default_provenance(&cur.coverage, &cur.issues);
    let id = base_multi.issues[0].id.clone();
    let e = &cur.compare_to(&base_multi).unwrap().issues[&id];
    assert_eq!(
        (e.state, e.reason.as_deref()),
        (Unknown, Some("coverage_changed"))
    );

    let mut maxed = large_file_report();
    let c = cov_mut(&mut maxed);
    c.status = Partial;
    c.limitations = vec![
        lim("unresolved_edge", usize::MAX, "a"),
        lim("unresolved_edge", 5, "b"),
    ];
    assert_eq!(
        c.unresolved_limitation_counts().get("unresolved_edge"),
        Some(&usize::MAX)
    );
    assert!(maxed.coverage_downgrades(&maxed).is_empty());
}

#[test]
fn validates_metadata_suppression_provenance_coverage_and_baseline_errors() {
    let cases: [(&str, Mutate); 15] = [
        ("producer version", |r| r.producer.version = "  ".into()),
        ("producer revision", |r| {
            r.producer.revision = Some(" ".into())
        }),
        ("measurement name", |r| {
            ev0(r).measurements.push(meas(" ", 1.0, None, None, "u"))
        }),
        ("1-based line number", |r| {
            ev0(r).locations.push(loc("src/lib.rs", Some(0), None))
        }),
        ("symbol must be omitted", |r| {
            ev0(r)
                .locations
                .push(loc("src/lib.rs", Some(1), Some("  ")))
        }),
        ("symbol subject must name a symbol", |r| {
            let entity = EntityRef {
                key: "fn".into(),
                path: "src/lib.rs".into(),
                symbol: Some(" ".into()),
            };
            set_subj(r, Subject::Symbol { entity });
        }),
        ("Windows drive-relative path", |r| {
            let entity = EntityRef::new("file", "C:src/lib.rs", None);
            set_subj(r, Subject::File { entity });
        }),
        ("cannot be observed with non-empty limitations", |r| {
            cov_mut(r).limitations = lims("parse_failure", 1);
        }),
        ("duplicate coverage limitation code", |r| {
            cov_mut(r).status = Partial;
            cov_mut(r).limitations =
                vec![lim("parse_failure", 1, "a"), lim("parse_failure", 1, "b")];
        }),
        ("non-empty message", |r| {
            cov_mut(r).status = Partial;
            cov_mut(r).limitations = vec![lim("parse_failure", 1, "   ")];
        }),
        ("control characters or leading/trailing whitespace", |r| {
            cov_mut(r)
                .languages
                .insert(" ru\x07st".into(), LanguageCoverage::default());
        }),
        ("safe dotted identifier", |r| {
            let p = AnalysisProvenance {
                config_digest: "c".into(),
                policy_digest: "p".into(),
            };
            r.provenance.analyses.insert("BAD/A".into(), p);
        }),
        ("rule provenance fields must not be empty", |r| {
            let p = RuleProvenance {
                semantic_version: " ".into(),
                evaluation_digest: "e".into(),
            };
            r.provenance.rules.insert("acme.o.r".into(), p);
        }),
        ("does not match sum of by_rule", |r| {
            r.suppression.evidence_count = 2;
            r.suppression.by_rule.insert(LF.into(), 1);
        }),
        ("overflow", |r| {
            r.suppression.evidence_count = usize::MAX;
            r.suppression.by_rule =
                BTreeMap::from([(LF.into(), usize::MAX), ("reforge.codebase.b".into(), 1)]);
        }),
    ];
    for (expected, mutate) in cases {
        let mut r = large_file_report();
        mutate(&mut r);
        r.issues[0].content_fingerprint = content_fingerprint(&r.issues[0]);
        err_has(&r, expected);
    }

    let mut base = large_file_report();
    let pid = base.issues[0].id.clone();
    for (entries, expected) in [
        (vec![(pid.clone(), ent(Absent, None))], "`absent`"),
        (vec![(pid.clone(), ent(Unknown, None))], "non-empty reason"),
        (
            vec![(pid.clone(), ent(Unchanged, Some("x")))],
            "`unchanged`",
        ),
        (
            vec![
                (pid, ent(Unchanged, None)),
                ("ri7-0123456789abcdef0123".into(), ent(New, None)),
            ],
            "`new`",
        ),
    ] {
        set_baseline(&mut base, entries);
        err_has(&base, expected);
    }
}

#[path = "validation_tests/coverage_tests.rs"]
mod coverage_tests;
