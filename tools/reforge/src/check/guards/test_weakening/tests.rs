use super::*;
use vacuous::is_vacuous_assertion;

#[test]
fn catches_broad_vacuous_assertions_without_flagging_real_checks() {
    for (path, vacuous) in [
        ("Test.java", "assertTrue(true);"),
        ("Test.java", "assertTrue(true, \"always\")"),
        ("test.rs", "assert!(true)"),
        ("test.rs", "assert!(true, \"msg\");"),
        ("test.rs", "assert!(1 == 1, \"ok\");"),
        ("test.rs", "assert_eq!(1, 1);"),
        ("test.rs", "assert_eq!(true, true, \"msg\");"),
        ("test.ts", "expect(true).toBe(true);"),
        ("test.ts", "expect(true).toBeTruthy();"),
        ("test.ts", "expect(1).toEqual(1)"),
        ("test.py", "assert 1 == 1"),
        ("test.py", "assert True"),
        ("test.py", "assert True, \"always\""),
        ("test.py", "self.assertTrue(True)"),
        ("test.py", "self.assertEqual(1, 1)"),
        ("foo_test.go", "assert.True(t, true)"),
        ("foo_test.go", "assert.Equal(t, 1, 1)"),
        ("Test.java", "class T { void t() { assertTrue(true); } }"),
        ("test.rs", "#[test] fn ok() { assert!(true, \"msg\"); }"),
        ("test.py", "def test_t(): assert 1 == 1"),
        ("test.rs", "fn f<'a>(s: &'a str) { assert!(true); }"),
    ] {
        assert!(
            is_vacuous_assertion(path, vacuous),
            "expected vacuous assertion to be caught ({path}): {vacuous}"
        );
    }

    for (path, real) in [
        ("Test.java", "assertTrue(is_valid);"),
        ("test.rs", "assert!(result.is_ok(), \"msg\");"),
        ("test.rs", "assert_eq!(actual, true);"),
        ("test.rs", "assert_eq!(count, 1);"),
        ("test.ts", "expect(result).toBe(true);"),
        ("test.py", "assert 1 + 1 == 2"),
        ("test.py", "assert actual == 1"),
        ("test.py", "self.assertEqual(actual, 1)"),
        ("foo_test.go", "assert.Equal(t, got, 1)"),
    ] {
        assert!(
            !is_vacuous_assertion(path, real),
            "real assertion must not be flagged as vacuous ({path}): {real}"
        );
    }
}

#[test]
fn catches_multiline_vacuous_assertion_and_does_not_count_as_real() {
    let file = ChangedFile {
        path: "tests/test_multiline.rs".into(),
        renamed_from: None,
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
    check_test_file_weakening(None, &file, &mut findings);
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
        renamed_from: None,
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
    check_test_file_weakening(None, &deleted, &mut findings);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(findings[0].issue_id.contains("test_file_deleted"));
    assert!(findings[0].message.contains("deletes test file"));
}

#[test]
fn handles_skip_markers_rust_lifetimes_and_skipif_non_fp() {
    assert!(!is_test_skip_line(
        "test.py",
        "@pytest.mark.skipif(sys.platform == 'win32', reason='POSIX')"
    ));
    assert!(!is_test_skip_line(
        "test.py",
        "@unittest.skipIf(True, 'env')"
    ));
    assert!(!is_test_skip_line("Test.java", "@DisabledOnOs(OS.WINDOWS)"));

    for (path, skip) in [
        ("test.py", "@pytest.mark.skip"),
        ("test.py", "@pytest.mark.skip(reason='flaky')"),
        ("Test.java", "@Disabled"),
        ("Test.java", "@Disabled(\"pending\")"),
        ("Test.java", "@Ignore"),
        ("Tests.cs", "[Fact(Skip = \"broken\")]"),
        ("Tests.cs", "[Theory(Skip=\"broken\")]"),
        ("test.ts", "test.todo('later')"),
        ("test.rs", "#[cfg(any())]"),
        ("test.rs", "let _: &'static str = \"ok\"; #[ignore]"),
        ("test.rs", "fn helper<'a>(x: &'a str) { #[ignore] }"),
    ] {
        assert!(
            is_test_skip_line(path, skip),
            "expected skip marker to fire ({path}): {skip}"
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
    let spans = inline_rust_test_spans(src);
    assert_eq!(spans, vec![(5, 14)], "spans={spans:?}");
}

#[test]
fn catches_net_assertion_loss_and_vacuous_replacement() {
    let net_loss_file = ChangedFile {
        path: "tests/test_calc.py".into(),
        renamed_from: None,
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
    check_test_file_weakening(None, &net_loss_file, &mut findings);
    assert!(
        findings.iter().any(|f| f.message.contains("net loss: 2")),
        "expected net assertion loss finding: {findings:?}"
    );

    let vacuous_replacement = ChangedFile {
        path: "tests/test_calc.rs".into(),
        renamed_from: None,
        is_new: false,
        is_deleted: false,
        net_lines: 0,
        ranges: Vec::new(),
        added_lines: vec![(2, "    assert!(true, \"placeholder\");".into())],
        removed_lines: vec![(2, "    assert_eq!(actual, expected);".into())],
        has_hunk_data: true,
    };
    let mut rep_findings = Vec::new();
    check_test_file_weakening(None, &vacuous_replacement, &mut rep_findings);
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

#[test]
fn catches_deleted_second_rust_inline_test_block_alongside_surviving_test_edit() {
    let surviving_src = r#"pub fn prod() -> i32 { 1 }

#[cfg(test)]
mod surviving_tests {
    #[test]
    fn keeps_running() {
        assert_eq!(super::prod(), 1);
    }
}
"#;
    let file = ChangedFile {
        path: "src/lib.rs".into(),
        renamed_from: None,
        is_new: false,
        is_deleted: false,
        net_lines: -8,
        ranges: Vec::new(),
        added_lines: vec![(6, "    fn keeps_running() {".into())],
        removed_lines: vec![
            (6, "    fn old_name() {".into()),
            (2, "#[cfg(test)]".into()),
            (2, "mod deleted_tests {".into()),
            (2, "    #[test]".into()),
            (2, "    fn removed_checks() {".into()),
            (2, "        assert_eq!(super::prod(), 1);".into()),
            (2, "        assert_ne!(super::prod(), 2);".into()),
            (2, "    }".into()),
            (2, "}".into()),
        ],
        has_hunk_data: true,
    };
    let mut findings = Vec::new();
    check_rust_inline_test_weakening(Some(surviving_src), &file, &mut findings);
    assert!(
        findings
            .iter()
            .any(|f| f.issue_id.contains("assertions_deleted")),
        "deleting a second #[cfg(test)] block must be caught even when another test block was edited: {findings:?}"
    );
}
