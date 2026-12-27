use super::*;

#[test]
fn catches_broad_vacuous_assertions_without_flagging_real_checks() {
    for vacuous in [
        "assertTrue(true);",
        "assertTrue(true, \"always\")",
        "assert!(true)",
        "assert!(true, \"msg\");",
        "assert!(1 == 1, \"ok\");",
        "assert_eq!(1, 1);",
        "assert_eq!(true, true, \"msg\");",
        "expect(true).toBe(true);",
        "expect(true).toBeTruthy();",
        "expect(1).toEqual(1)",
        "assert 1 == 1",
        "assert True",
        "assert True, \"always\"",
        "self.assertTrue(True)",
        "self.assertEqual(1, 1)",
        "assert.True(t, true)",
        "assert.Equal(t, 1, 1)",
        "class T { void t() { assertTrue(true); } }",
        "#[test] fn ok() { assert!(true, \"msg\"); }",
        "def test_t(): assert 1 == 1",
        "fn f<'a>(s: &'a str) { assert!(true); }",
    ] {
        assert!(
            is_vacuous_assertion(vacuous, vacuous.contains("fn ")),
            "expected vacuous assertion to be caught: {vacuous}"
        );
    }

    for real in [
        "assertTrue(is_valid);",
        "assert!(result.is_ok(), \"msg\");",
        "assert_eq!(actual, true);",
        "assert_eq!(count, 1);",
        "expect(result).toBe(true);",
        "assert 1 + 1 == 2",
        "assert actual == 1",
        "self.assertEqual(actual, 1)",
        "assert.Equal(t, got, 1)",
    ] {
        assert!(
            !is_vacuous_assertion(real, false),
            "real assertion must not be flagged as vacuous: {real}"
        );
    }
}

#[test]
fn catches_multiline_vacuous_assertion_and_does_not_count_as_real() {
    let file = ChangedFile {
        path: "tests/test_multiline.rs".into(),
        is_new: false,
        is_deleted: false,
        net_lines: 2,
        ranges: Vec::new(),
        added_lines: vec![
            (10, "    assert!(".into()),
            (11, "        true".into()),
            (12, "    );".into()),
        ],
        removed_lines: vec![(10, "    assert_eq!(actual, expected);".into())],
        has_hunk_data: true,
    };
    let mut findings = Vec::new();
    check_test_file_weakening(&file, &mut findings);
    assert!(
        findings
            .iter()
            .any(|f| f.message.contains("tautological assertion")
                && f.changed_locations[0].line == Some(10)),
        "expected vacuous_assertion on multiline assert!(true): {findings:?}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f.message.contains("replaces 1 real test assertion")),
        "multiline vacuous assert must NOT be counted as real: {findings:?}"
    );
}

#[test]
fn catches_deleted_test_file() {
    let deleted = ChangedFile {
        path: "tests/test_deleted.py".into(),
        is_new: false,
        is_deleted: true,
        net_lines: -3,
        ranges: Vec::new(),
        added_lines: Vec::new(),
        removed_lines: vec![
            (1, "def test_important():".into()),
            (1, "    assert compute() == 42".into()),
        ],
        has_hunk_data: true,
    };
    let mut findings = Vec::new();
    check_test_file_weakening(&deleted, &mut findings);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(findings[0].issue_id.contains("test_file_deleted"));
    assert!(findings[0].message.contains("deletes test file"));
}

#[test]
fn handles_skip_markers_rust_lifetimes_and_skipif_non_fp() {
    assert!(!is_test_skip_line(
        "@pytest.mark.skipif(sys.platform == 'win32', reason='POSIX')",
        false
    ));
    assert!(!is_test_skip_line(
        "@unittest.skipIf(True, 'env')",
        false
    ));
    assert!(!is_test_skip_line("@DisabledOnOs(OS.WINDOWS)", false));

    for skip in [
        "@pytest.mark.skip",
        "@pytest.mark.skip(reason='flaky')",
        "@Disabled",
        "@Disabled(\"pending\")",
        "@Ignore",
        "[Fact(Skip = \"broken\")]",
        "[Theory(Skip=\"broken\")]",
        "test.todo('later')",
        "#[cfg(any())]",
        "let _: &'static str = \"ok\"; #[ignore]",
        "fn helper<'a>(x: &'a str) { #[ignore] }",
    ] {
        assert!(
            is_test_skip_line(skip, skip.contains("#[")),
            "expected skip marker to fire: {skip}"
        );
    }
}

#[test]
fn finds_rust_inline_cfg_test_spans_with_raw_strings_and_char_braces() {
    let src = r####"pub fn prod() -> char {
    '{'
}

#[cfg(test)]
mod tests {
    #[test]
    fn checks() {
        let raw = r#"} not a closing brace {"#;
        let ch = '}';
        assert_eq!(raw.len(), 23);
        assert_eq!(ch, '}');
    }
}

pub fn after() {}
"####;
    let spans = inline_rust::find_rust_inline_test_spans(src);
    assert_eq!(spans, vec![(5, 14)], "spans={spans:?}");
}

#[test]
fn catches_net_assertion_loss_and_vacuous_replacement() {
    let net_loss_file = ChangedFile {
        path: "tests/test_calc.py".into(),
        is_new: false,
        is_deleted: false,
        net_lines: -3,
        ranges: Vec::new(),
        added_lines: vec![(2, "    assert result == 42".into())],
        removed_lines: vec![
            (2, "    assert a == 1".into()),
            (2, "    assert b == 2".into()),
            (2, "    assert c == 3".into()),
        ],
        has_hunk_data: true,
    };
    let mut findings = Vec::new();
    check_test_file_weakening(&net_loss_file, &mut findings);
    assert!(
        findings.iter().any(|f| f.message.contains("net loss: 2")),
        "expected net assertion loss finding: {findings:?}"
    );

    let vacuous_replacement = ChangedFile {
        path: "tests/test_calc.rs".into(),
        is_new: false,
        is_deleted: false,
        net_lines: 0,
        ranges: Vec::new(),
        added_lines: vec![(2, "    assert!(true, \"placeholder\");".into())],
        removed_lines: vec![(2, "    assert_eq!(actual, expected);".into())],
        has_hunk_data: true,
    };
    let mut rep_findings = Vec::new();
    check_test_file_weakening(&vacuous_replacement, &mut rep_findings);
    assert!(
        rep_findings
            .iter()
            .any(|f| f.message.contains("tautological assertion")),
        "expected vacuous_assertion: {rep_findings:?}"
    );
    assert!(
        rep_findings
            .iter()
            .any(|f| f.message.contains("replaces 1 real test assertion")),
        "expected vacuous replacement finding: {rep_findings:?}"
    );
}
