use super::*;

fn zero_issue_report() -> Report {
    let mut r = large_file_report();
    r.issues.clear();
    r.summary.issue_count = 0;
    r.summary.evidence_count = 0;
    r
}

fn set_lang(r: &mut Report, name: &str, l: LanguageCoverage) {
    cov_mut(r).languages.insert(name.into(), l);
}

fn set_rule(r: &mut Report, name: &str, re: RuleExecution) {
    cov_mut(r).rules.insert(name.into(), re);
}

fn assert_state(cur: &Report, base: &Report, id: &str, expected: BaselineState) {
    assert_eq!(cur.compare_to(base).unwrap().issues[id].state, expected);
}

fn assert_unknown(cur: &Report, base: &Report, id: &str, reason: &str) {
    let e = &cur.compare_to(base).unwrap().issues[id];
    assert_eq!((e.state, e.reason.as_deref()), (Unknown, Some(reason)));
}

#[test]
fn analysis_and_language_coverage_changes_vs_clean_inventory_changes() {
    let mut base = large_file_report();
    cov_mut(&mut base).scanned_files = 3;
    set_lang(
        &mut base,
        "rust",
        lang(Observed, vec![("calls", cap(Observed, vec![]))], vec![]),
    );
    set_lang(&mut base, "python", lang(Observed, vec![], vec![]));
    let id = base.issues[0].id.clone();

    let mut clean = base.clone();
    cov_mut(&mut clean).scanned_files = 2;
    lang_mut(&mut clean, "codebase", "rust").files = 10;
    cov_mut(&mut clean).languages.remove("python");
    assert!(clean.coverage_downgrades(&base).is_empty());
    assert_state(&clean, &base, &id, Unchanged);

    let mut partial = base.clone();
    cov_mut(&mut partial).status = Partial;
    cov_mut(&mut partial).limitations = lims("parse_failure", 1);
    assert_unknown(&partial, &base, &id, "coverage_changed");

    let mut cap_drop = base.clone();
    cap_mut(&mut cap_drop, "rust", "calls").status = Partial;
    assert_state(&cap_drop, &base, &id, Unknown);

    let mut lang_removed = base.clone();
    cov_mut(&mut lang_removed).languages.clear();
    assert_state(&lang_removed, &base, &id, Unknown);
}

#[test]
fn rule_coverage_comparability_for_not_applicable_and_partial_unsupported_language() {
    let base = large_file_report();
    let id = base.issues[0].id.clone();

    let mut na = zero_issue_report();
    set_rule(&mut na, LF, rule(NotApplicable, Enable, vec![]));
    assert_unknown(&na, &base, &id, "coverage_changed");

    let mut p_base = large_file_report();
    set_rule(
        &mut p_base,
        LF,
        rule(Partial, Enable, lims("unsupported_language", 2)),
    );
    assert_state(&p_base, &p_base, &id, Unchanged);

    let mut count_up = p_base.clone();
    rule_mut(&mut count_up, LF).limitations = lims("unsupported_language", 3);
    assert!(count_up.coverage_downgrades(&p_base).is_empty());
    assert_state(&count_up, &p_base, &id, Unknown);

    let mut parse_err = p_base.clone();
    rule_mut(&mut parse_err, LF)
        .limitations
        .push(lim("parse_failure", 1, "e"));
    assert_state(&parse_err, &p_base, &id, Unknown);
}

#[test]
fn static_unsupported_capabilities_remain_comparable_until_coverage_changes() {
    let make = |calls, field, l_lims, with_issue| {
        let mut r = if with_issue {
            large_file_report()
        } else {
            zero_issue_report()
        };
        let mut c = r.coverage.remove("codebase").unwrap();
        c.languages.insert(
            "rust".into(),
            lang(Partial, vec![("calls", calls), ("field", field)], l_lims),
        );
        r.coverage.insert("acme.static".into(), c);
        if with_issue {
            r.issues[0].analysis = "acme.static".into();
            r.issues[0].content_fingerprint = content_fingerprint(&r.issues[0]);
        }
        r.provenance = default_provenance(&r.coverage, &r.issues);
        r
    };

    let obs = || cap(Observed, vec![]);
    let unsup = || cap(Unsupported, lims("field_access_unsupported", 1));
    let base = make(obs(), unsup(), vec![], true);
    base.validate().unwrap();
    let id = base.issues[0].id.clone();

    assert_state(&base, &base, &id, Unchanged);
    let mut resolved = make(obs(), unsup(), vec![], false);
    lang_mut(&mut resolved, "acme.static", "rust").files = 5;
    assert_state(&resolved, &base, &id, Absent);

    let down = make(
        cap(Partial, lims("unresolved_edge", 1)),
        unsup(),
        vec![],
        true,
    );
    assert_eq!(down.coverage_downgrades(&base), ["acme.static"]);
    assert_state(&down, &base, &id, Unknown);
    assert_state(&down, &down, &id, Unknown);
    assert_state(&make(obs(), obs(), vec![], true), &base, &id, Unknown);
    assert_state(
        &make(obs(), unsup(), lims("parse_failure", 1), true),
        &base,
        &id,
        Unknown,
    );

    let mut unexplained = base.clone();
    lang_mut(&mut unexplained, "acme.static", "rust")
        .capabilities
        .clear();
    assert_state(&unexplained, &unexplained, &id, Unknown);
}

#[test]
fn unrelated_language_parse_failure_and_partial_analysis_child_explanations() {
    let mut base = large_file_report();
    cov_mut(&mut base).status = Partial;
    cov_mut(&mut base).limitations = lims("parse_failure", 1);
    set_lang(
        &mut base,
        "bash",
        lang(Partial, vec![], lims("parse_failure", 1)),
    );
    let id = base.issues[0].id.clone();
    assert_state(&base, &base, &id, Unchanged);

    let mut more = base.clone();
    cov_mut(&mut more).limitations[0].count = 2;
    lang_mut(&mut more, "codebase", "bash").limitations[0].count = 2;
    assert_state(&more, &base, &id, Unknown);

    let mut rule_err = base.clone();
    rule_mut(&mut rule_err, LF).status = Partial;
    rule_mut(&mut rule_err, LF).limitations = lims("parse_failure", 1);
    assert_state(&rule_err, &rule_err, &id, Unknown);

    let cases: [(&str, Mutate, BaselineState); 5] = [
        (
            "partial_cap",
            |r| {
                set_lang(
                    r,
                    "rs",
                    lang(
                        Partial,
                        vec![("s", cap(Partial, lims("unsupported_language", 1)))],
                        vec![],
                    ),
                )
            },
            Unchanged,
        ),
        (
            "unsupported_lang",
            |r| set_lang(r, "zig", lang(Unsupported, vec![], vec![])),
            Unchanged,
        ),
        ("no_child", |_| {}, Unknown),
        (
            "na_lang",
            |r| set_lang(r, "md", lang(NotApplicable, vec![], vec![])),
            Unknown,
        ),
        (
            "cap_io_fail",
            |r| {
                set_lang(
                    r,
                    "rs",
                    lang(
                        Partial,
                        vec![("s", cap(Unsupported, lims("source_read_failure", 1)))],
                        vec![],
                    ),
                )
            },
            Unknown,
        ),
    ];
    for (name, setup, expected) in cases {
        let mut r = large_file_report();
        cov_mut(&mut r).status = Partial;
        setup(&mut r);
        let rid = r.issues[0].id.clone();
        assert_eq!(
            r.compare_to(&r).unwrap().issues[&rid].state,
            expected,
            "{name}"
        );
    }
}

#[test]
fn coverage_downgrades_catches_dropped_analysis_degraded_children_and_disabled_rules() {
    let mut base = large_file_report();
    let sec = AnalysisCoverage {
        status: Observed,
        scanned_files: 1,
        languages: BTreeMap::new(),
        rules: BTreeMap::new(),
        limitations: vec![],
    };
    base.coverage.insert("acme.sec".into(), sec);
    set_lang(&mut base, "rust", LanguageCoverage::default());
    set_rule(
        &mut base,
        "reforge.codebase.opt",
        rule(NotApplicable, Enable, vec![]),
    );
    base.provenance = default_provenance(&base.coverage, &base.issues);

    let cases: [(&str, Mutate); 5] = [
        ("new_lang", |r| {
            set_lang(r, "py", lang(Partial, vec![], vec![]))
        }),
        ("new_cap", |r| {
            lang_mut(r, "codebase", "rust")
                .capabilities
                .insert("i".into(), cap(Unsupported, vec![]));
        }),
        ("new_rule", |r| {
            set_rule(r, "reforge.codebase.n", rule(Partial, Enable, vec![]))
        }),
        ("lim_na", |r| {
            set_rule(
                r,
                "reforge.codebase.l",
                rule(NotApplicable, Enable, lims("policy_not_configured", 1)),
            )
        }),
        ("na_to_partial", |r| {
            rule_mut(r, "reforge.codebase.opt").status = Partial
        }),
    ];
    for (name, mutate) in cases {
        let mut c = base.clone();
        mutate(&mut c);
        assert_eq!(c.coverage_downgrades(&base), ["codebase"], "{name}");
    }

    let mut dropped = base.clone();
    dropped.coverage.remove("acme.sec");
    assert_eq!(dropped.coverage_downgrades(&base), ["acme.sec"]);

    let mut clean_na = base.clone();
    set_rule(
        &mut clean_na,
        "reforge.codebase.ok",
        rule(NotApplicable, Enable, vec![]),
    );
    assert!(clean_na.coverage_downgrades(&base).is_empty());

    let mut disabled = base.clone();
    rule_mut(&mut disabled, "reforge.codebase.opt").enabled_source = Disabled;
    assert_eq!(disabled.coverage_downgrades(&base), ["codebase"]);
    assert!(disabled.coverage_downgrades(&disabled).is_empty());
}

#[test]
fn per_rule_provenance_isolates_rules_missing_rule_and_cross_analysis_migration() {
    let mut base = large_file_report();
    set_rule(&mut base, "reforge.codebase.long_fn", obs_rule());
    base.issues.push(Issue::new(IssueInput {
        kind: IssueKind::Advisory,
        analysis: "codebase".into(),
        family: "reforge.codebase.fn_readability".into(),
        subject: Subject::Symbol {
            entity: EntityRef::new("fn:a", "src/a.rs", Some("w".into())),
        },
        title: "Long".into(),
        guidance: "Extract".into(),
        evidence: vec![Evidence::new("reforge.codebase.long_fn", "fn:a", "long")],
    }));
    base.summary.issue_count = 2;
    base.summary.evidence_count = 2;
    base.provenance = default_provenance(&base.coverage, &base.issues);
    let (file_id, fn_id) = (base.issues[0].id.clone(), base.issues[1].id.clone());

    let mut cur = base.clone();
    cur.provenance
        .analyses
        .get_mut("codebase")
        .unwrap()
        .config_digest = "cfg7-new".into();
    cur.provenance.rules.get_mut(LF).unwrap().evaluation_digest = "eval7-new".into();
    assert_unknown(
        &cur,
        &base,
        &file_id,
        &format!("rule_evaluation_changed:{LF}"),
    );
    assert_state(&cur, &base, &fn_id, Unchanged);

    let mut removed = zero_issue_report();
    cov_mut(&mut removed).rules.remove(LF);
    removed.provenance.rules.remove(LF);
    assert_unknown(
        &removed,
        &large_file_report(),
        &file_id,
        &format!("rule_not_evaluated:{LF}"),
    );

    let rehome = |analysis: &str, kind: IssueKind| {
        let mut r = large_file_report();
        let c = r.coverage.remove("codebase").unwrap();
        r.coverage.insert(analysis.into(), c);
        r.issues[0].analysis = analysis.into();
        r.issues[0].kind = kind;
        r.issues[0].content_fingerprint = content_fingerprint(&r.issues[0]);
        r.provenance = default_provenance(&r.coverage, &r.issues);
        r
    };
    let alpha = rehome("acme.alpha", IssueKind::Advisory);
    assert_unknown(
        &rehome("acme.beta", IssueKind::Advisory),
        &alpha,
        &file_id,
        "analysis_changed",
    );
    assert_unknown(
        &rehome("acme.beta", IssueKind::Policy),
        &alpha,
        &file_id,
        "policy_issue:analysis_changed",
    );
}

#[test]
fn aggregate_limitations_dedups_capabilities_skips_disabled_rules_and_sums_languages() {
    let pc = |code, n| cap(Partial, lims(code, n));
    let cov = AnalysisCoverage {
        status: Partial,
        scanned_files: 6,
        languages: BTreeMap::from([
            (
                "python".into(),
                lang(
                    Partial,
                    vec![("c", pc("unresolved_call", 3))],
                    lims("parse_failure", 1),
                ),
            ),
            (
                "rust".into(),
                lang(
                    Partial,
                    vec![
                        ("c", pc("unresolved_call", 5)),
                        ("s", pc("unresolved_call", 5)),
                    ],
                    lims("parse_failure", 2),
                ),
            ),
            (
                "zig".into(),
                lang(Unsupported, vec![], lims("unsupported_language", 1)),
            ),
        ]),
        rules: BTreeMap::from([
            (
                "reforge.codebase.on".into(),
                rule(Partial, Enable, lims("rule_limit", 4)),
            ),
            (
                "reforge.codebase.off".into(),
                rule(Partial, Disabled, lims("disabled_only", 9)),
            ),
        ]),
        limitations: lims("parse_failure", 3),
    };
    let agg = cov.aggregate_limitations();
    let by: BTreeMap<&str, &CoverageLimitation> =
        agg.iter().map(|i| (i.code.as_str(), i)).collect();
    assert!(!by.contains_key("disabled_only"));
    assert_eq!(
        (
            by["rule_limit"].count,
            by["unresolved_call"].count,
            by["parse_failure"].count
        ),
        (4, 8, 3)
    );
    assert!(
        by["unresolved_call"].message.contains("python: 3")
            && by["unresolved_call"].message.contains("rust: 5")
    );
    assert!(by["parse_failure"].message.contains("python: 1"));
    assert_eq!(
        by["unsupported_language"].message,
        "unsupported language(s) skipped: zig"
    );
}

#[test]
fn baseline_comparability_unknowns_covers_zero_issue_drift_disabled_rules_and_policy_na() {
    let (dis, arch) = ("reforge.codebase.dis", "reforge.codebase.arch");
    let mut base = zero_issue_report();
    set_rule(&mut base, dis, rule(NotApplicable, Disabled, vec![]));
    let policy_na = rule(NotApplicable, Enable, lims("policy_not_configured", 1));
    set_rule(&mut base, arch, policy_na);
    base.provenance = default_provenance(&base.coverage, &[]);
    let orphan = AnalysisProvenance {
        config_digest: "c1".into(),
        policy_digest: "p1".into(),
    };
    base.provenance.analyses.insert("acme.o".into(), orphan);
    base.validate().unwrap();
    assert!(base.baseline_comparability_unknowns(&base).is_empty());

    let mut dis_drift = base.clone();
    rule_mut(&mut dis_drift, dis).status = Partial;
    rule_mut(&mut dis_drift, dis).limitations = lims("unsupported_language", 2);
    dis_drift
        .provenance
        .rules
        .get_mut(dis)
        .unwrap()
        .evaluation_digest = "e2".into();
    assert!(dis_drift.coverage_downgrades(&base).is_empty());
    assert!(dis_drift.baseline_comparability_unknowns(&base).is_empty());

    let lf_key = format!("provenance:{LF}");
    let cases: [(Mutate, &str, &str); 5] = [
        (
            |r| r.provenance.scope_digest = "s2".into(),
            "provenance:scope",
            "scope_changed",
        ),
        (
            |r| {
                r.provenance
                    .analyses
                    .get_mut("acme.o")
                    .unwrap()
                    .config_digest = "c2".into()
            },
            "provenance:acme.o",
            "analysis_config_changed",
        ),
        (
            |r| {
                r.provenance
                    .analyses
                    .get_mut("acme.o")
                    .unwrap()
                    .policy_digest = "p2".into()
            },
            "provenance:acme.o",
            "analysis_policy_changed",
        ),
        (
            |r| rule_mut(r, LF).maturity = RuleMaturity::Stable,
            &lf_key,
            "coverage_changed",
        ),
        (
            |r| {
                cov_mut(r).status = Partial;
                cov_mut(r).limitations = lims("parse_failure", 1);
            },
            "coverage:codebase",
            "coverage_changed",
        ),
    ];
    for (mutate, key, reason) in cases {
        let mut r = base.clone();
        mutate(&mut r);
        assert_eq!(
            r.baseline_comparability_unknowns(&base),
            [(key.into(), reason.into())]
        );
    }

    let mut persistent = base.clone();
    rule_mut(&mut persistent, LF).status = Partial;
    rule_mut(&mut persistent, LF).limitations = lims("parse_failure", 1);
    let u = persistent.baseline_comparability_unknowns(&persistent);
    assert!(u.contains(&(lf_key, "coverage_changed".into())));

    let mut bad_na = base.clone();
    rule_mut(&mut bad_na, arch).limitations[0].code = "parse_failure".into();
    let u = bad_na.baseline_comparability_unknowns(&bad_na);
    assert!(u.contains(&(format!("provenance:{arch}"), "coverage_changed".into())));
}
