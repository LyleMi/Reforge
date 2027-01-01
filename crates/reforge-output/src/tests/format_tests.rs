use super::*;
use BaselineState::{Absent, Unknown};
use CoverageStatus::{NotApplicable, Partial};
use RuleMaturity::{Preview, Stable};
use ThresholdComparison::{Gt, Gte, Lt};

fn loc(path: &str, line: Option<usize>, sym: Option<&str>) -> Location {
    Location {
        path: path.into(),
        line,
        symbol: sym.map(str::to_owned),
    }
}

fn meas(name: &str, value: f64, thr: f64, cmp: ThresholdComparison, unit: &str) -> Measurement {
    Measurement {
        name: name.into(),
        value,
        threshold: Some(thr),
        comparison: Some(cmp),
        unit: unit.into(),
    }
}

fn uri(v: &serde_json::Value) -> &str {
    v["physicalLocation"]["artifactLocation"]["uri"]
        .as_str()
        .unwrap()
}

fn start_line(v: &serde_json::Value) -> u64 {
    v["physicalLocation"]["region"]["startLine"]
        .as_u64()
        .unwrap()
}

fn mk_issue(kind: IssueKind, family: &str, subject: Subject, evidence: Vec<Evidence>) -> Issue {
    Issue::new(IssueInput {
        kind,
        analysis: "codebase".into(),
        family: family.into(),
        subject,
        title: "Title".into(),
        guidance: "Fix.".into(),
        evidence,
    })
}

fn report_from_issues(issues: Vec<Issue>) -> Report {
    let mut r = report_with_issue();
    let cov = r.coverage.get_mut("codebase").unwrap();
    cov.languages.clear();
    cov.rules.clear();
    for issue in &issues {
        for ev in &issue.evidence {
            cov.rules
                .entry(ev.rule.clone())
                .or_insert_with(|| active_rule(Stable));
        }
    }
    r.summary.issue_count = issues.len();
    r.summary.evidence_count = issues.iter().map(|i| i.evidence.len()).sum();
    r.provenance = test_provenance(&r.coverage, &issues);
    r.issues = issues;
    r
}

fn sarif_uris(paths: &[&str], via_write: bool) -> Vec<String> {
    let mut ev = Evidence::new("reforge.codebase.large_file", "paths", "paths");
    ev.locations = paths
        .iter()
        .enumerate()
        .map(|(i, p)| loc(p, Some(i + 1), None))
        .collect();
    let mut r = report_with_issue();
    r.issues[0].evidence = vec![ev];
    r.issues[0].content_fingerprint = reforge_schema::content_fingerprint(&r.issues[0]);
    let parsed = if via_write {
        let mut out = Vec::new();
        write_report(&mut out, &r, OutputFormat::Sarif).unwrap();
        serde_json::from_slice(&out).unwrap()
    } else {
        sarif(&r)
    };
    let res = &parsed["runs"][0]["results"][0];
    let mut uris = vec![uri(&res["locations"][0]).to_owned()];
    if let Some(rel) = res["relatedLocations"].as_array() {
        uris.extend(rel.iter().map(|v| uri(v).to_owned()));
    }
    uris
}

#[test]
fn sarif_is_deterministic_percent_encodes_uris_emits_unique_names_and_skips_disabled_rules() {
    let make = |a1: &str, a2: &str| {
        let mut long_ev = Evidence::new("reforge.codebase.long_fn", a1, "120 lines");
        long_ev.locations = vec![loc("src/my dir/file#1 [id].rs", Some(0), Some("f"))];
        let mut complex_ev = Evidence::new("reforge.codebase.complex_fn", a2, "complex");
        complex_ev.locations = vec![loc("src/café.rs", Some(15), Some("f"))];
        let entity = EntityRef::new("sym:a", "src/lib.rs", Some("f".into()));
        let issue = mk_issue(
            IssueKind::Policy,
            "reforge.codebase.fn_readability",
            Subject::Symbol { entity },
            vec![long_ev, complex_ev],
        );
        let mut r = report_from_issues(vec![issue]);
        let rules = &mut r.coverage.get_mut("codebase").unwrap().rules;
        rules.insert("acme.codebase.foo_bar".into(), active_rule(Preview));
        rules.insert("acme.codebase.foo-bar".into(), active_rule(Preview));
        let mut dis = active_rule(Preview);
        dis.status = NotApplicable;
        dis.enabled_source = RuleActivation::Disabled;
        rules.insert("reforge.codebase.disabled".into(), dis);
        r.provenance = test_provenance(&r.coverage, &r.issues);
        r
    };

    let (a, b) = (sarif(&make("a-1", "a-2")), sarif(&make("a-99", "a-0")));
    let res = &a["runs"][0]["results"][0];
    assert_eq!(res["ruleId"], "reforge.codebase.complex_fn");
    assert_eq!(res["ruleId"], b["runs"][0]["results"][0]["ruleId"]);
    assert_eq!(res["locations"], b["runs"][0]["results"][0]["locations"]);
    let loc0 = &res["locations"][0];
    let rel0 = &res["relatedLocations"][0];
    assert_eq!((uri(loc0), start_line(loc0)), ("src/caf%C3%A9.rs", 15));
    assert_eq!(
        (uri(rel0), start_line(rel0)),
        ("src/my%20dir/file%231%20%5Bid%5D.rs", 1)
    );

    let rules = a["runs"][0]["tool"]["driver"]["rules"].as_array().unwrap();
    assert!(!rules.iter().any(|r| r["id"] == "reforge.codebase.disabled"));
    let names: BTreeSet<&str> = rules.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), rules.len());
}

#[test]
fn sarif_encodes_unc_windows_drive_posix_colon_and_verbatim_paths() {
    let paths = [
        "//server/share/src/lib.rs",
        "C:/repo/src/lib.rs",
        "/tmp/my dir/lib.rs",
        "//?/Volume{1234}/foo.rs",
        "//./pipe/foo",
    ];
    let expected = vec![
        "file:////./pipe/foo",
        "file:////%3F/Volume%7B1234%7D/foo.rs",
        "file://server/share/src/lib.rs",
        "file:///tmp/my%20dir/lib.rs",
        "file:///C:/repo/src/lib.rs",
    ];
    assert_eq!(sarif_uris(&paths, true), expected);
    assert_eq!(sarif_uris(&["a:b.rs"], false), vec!["a%3Ab.rs"]);
}

#[test]
fn sarif_deduplicates_related_locations_and_sorts_results_and_group_members() {
    let mut dup = Evidence::new("reforge.codebase.b_rule", "b", "dup");
    dup.locations = vec![
        loc("src/lib.rs", Some(10), Some("alpha")),
        loc("src/lib.rs", Some(10), Some("alpha")),
        loc("src/lib.rs", Some(10), Some("beta")),
        loc("src/other.rs", Some(20), None),
    ];
    let i1 = mk_issue(
        IssueKind::Advisory,
        "reforge.codebase.decomposition",
        Subject::File {
            entity: EntityRef::new("f:lib", "src/lib.rs", None),
        },
        vec![Evidence::new("reforge.codebase.a_rule", "a", "no loc"), dup],
    );
    let i2 = mk_issue(
        IssueKind::Advisory,
        "reforge.codebase.duplication",
        Subject::Group {
            members: vec![
                EntityRef::new("f:z", "src/z.rs", None),
                EntityRef::new("f:a", "src/a.rs", None),
            ],
        },
        vec![Evidence::new("reforge.codebase.b_rule", "g", "copy")],
    );

    let report = report_from_issues(vec![i1.clone(), i2.clone()]);
    let mut rev = report.clone();
    rev.issues.reverse();
    let rendered = sarif(&report);
    assert_eq!(rendered, sarif(&rev));

    let results = rendered["runs"][0]["results"].as_array().unwrap();
    let find = |id: &str| {
        results
            .iter()
            .find(|r| r["partialFingerprints"]["reforgeIssueId/v7"] == id)
            .unwrap()
    };
    let rel = find(&i1.id)["relatedLocations"].as_array().unwrap();
    assert_eq!(rel.len(), 2);
    assert_eq!(rel[0]["message"]["text"], "reforge.codebase.b_rule: beta");
    assert_eq!(uri(&rel[1]), "src/other.rs");
    let g_uris: Vec<&str> = find(&i2.id)["locations"]
        .as_array()
        .unwrap()
        .iter()
        .map(uri)
        .collect();
    assert_eq!(g_uris, vec!["src/a.rs", "src/z.rs"]);
}

#[test]
fn human_output_sorts_evidence_locations_measurements_and_distinguishes_comparisons() {
    let render = |rev: bool| {
        let mut ev = Evidence::new("reforge.codebase.a_rule", "a", "rule a");
        ev.locations = vec![
            loc("src/b.rs", Some(20), None),
            loc("src/a.rs", Some(10), None),
        ];
        ev.measurements = vec![
            meas("z.m", 40.0, 80.0, Lt, "pct"),
            meas("m.m", 45.0, 30.0, Gte, "lines"),
            meas("a.m", 120.0, 80.0, Gt, "lines"),
        ];
        let mut evidence = vec![ev, Evidence::new("reforge.codebase.b_rule", "b", "rule b")];
        let mut unused = vec!["z_rule: src/z.rs".into(), "a_rule: src/a.rs".into()];
        if rev {
            evidence[0].locations.reverse();
            evidence[0].measurements.reverse();
            evidence.reverse();
            unused.reverse();
        }
        let mut r = report_with_issue();
        let issue = &mut r.issues[0];
        issue.kind = IssueKind::Policy;
        issue.evidence = evidence;
        issue.content_fingerprint = reforge_schema::content_fingerprint(issue);
        r.summary.evidence_count = 2;
        r.suppression.unused_config_suppressions = unused;
        let rules = &mut r.coverage.get_mut("codebase").unwrap().rules;
        rules.insert("reforge.codebase.a_rule".into(), active_rule(Stable));
        rules.insert("reforge.codebase.b_rule".into(), active_rule(Preview));
        r.provenance = test_provenance(&r.coverage, &r.issues);
        let mut out = Vec::new();
        write_report(&mut out, &r, OutputFormat::Human).unwrap();
        String::from_utf8(out).unwrap()
    };

    let text = render(false);
    assert_eq!(text, render(true));
    assert!(text.contains("kind: policy") && text.contains("locations: src/a.rs:10, src/b.rs:20"));
    assert!(text.contains("measurements: a.m=120 lines (threshold: > 80), m.m=45 lines (threshold: >= 30), z.m=40 pct (threshold: < 80)"));
    assert!(text.find("a_rule: src/a.rs").unwrap() < text.find("z_rule: src/z.rs").unwrap());
}

#[test]
fn sarif_discloses_run_properties_for_baseline_coverage_and_suppressions() {
    let mut clean = report_with_issue();
    clean
        .coverage
        .get_mut("codebase")
        .unwrap()
        .languages
        .clear();
    assert!(sarif(&clean)["runs"][0].get("properties").is_none());

    let mut r = report_with_issue();
    r.coverage.get_mut("codebase").unwrap().status = Partial;
    r.suppression = SuppressionSummary {
        evidence_count: 2,
        by_rule: BTreeMap::from([("reforge.codebase.large_file".into(), 2)]),
        unused_config_suppressions: vec!["z_rule @ src/z.rs".into(), "a_rule @ src/a.rs".into()],
    };
    let ent = |state, reason: Option<&str>| BaselineEntry {
        state,
        reason: reason.map(str::to_owned),
    };
    let (pid, aid, uid) = (
        r.issues[0].id.clone(),
        "ri7-0123456789abcdef0123".to_owned(),
        "ri7-0000000000000000000a".to_owned(),
    );
    r.baseline_comparison = Some(BaselineComparison {
        issues: BTreeMap::from([
            (pid, ent(Unknown, Some("scope_changed"))),
            (aid.clone(), ent(Absent, None)),
            (uid.clone(), ent(Unknown, Some("coverage_changed"))),
        ]),
    });

    let mut bytes = Vec::new();
    write_report(&mut bytes, &r, OutputFormat::Sarif).unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let p = &parsed["runs"][0]["properties"];
    assert_eq!(p["coverage"]["codebase"]["status"], "partial");
    assert_eq!(
        p["coverage"]["codebase"]["limitations"][0]["code"],
        "unresolved_direct_call"
    );
    assert_eq!(p["suppression"]["evidenceCount"], 2);
    assert_eq!(
        p["suppression"]["unusedConfigSuppressions"],
        serde_json::json!(["a_rule @ src/a.rs", "z_rule @ src/z.rs"])
    );
    assert_eq!(p["absentBaselineIssues"], serde_json::json!([aid]));
    let exp_u = serde_json::json!([{ "id": uid, "reason": "coverage_changed" }]);
    assert_eq!(p["unknownBaselineIssues"], exp_u);
}
