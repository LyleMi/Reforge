use anyhow::Result;

use super::super::rules::TEST_WEAKENING_RULE;
use super::super::git_diff::ChangedFile;
use super::super::hints::CheckFinding;
use super::super::ratchets::{is_comment_only_line, is_test_path, unignored_changed_files};
use super::{GuardAlert, GuardContext, guard_finding};

mod vacuous;
use vacuous::is_vacuous_assertion;

const TEST_SKIP_MARKERS: &[&str] = &[
    "#[ignore",
    "test.skip(",
    "it.skip(",
    "describe.skip(",
    "xit(",
    "xdescribe(",
    "@pytest.mark.skip",
    "@unittest.skip",
    "pytest.skip(",
    "t.Skip(",
    "t.SkipNow(",
];

pub(super) fn evaluate_test_weakening(
    ctx: &GuardContext<'_>,
    out: &mut Vec<CheckFinding>,
) -> Result<()> {
    for file in unignored_changed_files(ctx.config, ctx.scope, ctx.cli_ignore_paths)? {
        if is_test_path(&file.path) {
            check_test_file_weakening(file, out);
        }
    }
    Ok(())
}

#[derive(Default)]
struct AddedAssertionCounts {
    real: usize,
    vacuous: usize,
}

fn check_test_file_weakening(file: &ChangedFile, out: &mut Vec<CheckFinding>) {
    if !file.has_hunk_data {
        return;
    }
    let mut added = AddedAssertionCounts::default();
    for (line_no, raw_line) in &file.added_lines {
        check_test_added_line(&file.path, *line_no, raw_line, &mut added, out);
    }
    check_deleted_assertions(file, &added, out);
}

fn check_test_added_line(
    path: &str,
    line_no: usize,
    raw_line: &str,
    added: &mut AddedAssertionCounts,
    out: &mut Vec<CheckFinding>,
) {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() || is_comment_only_line(trimmed) {
        return;
    }
    if is_test_skip_line(trimmed) {
        out.push(guard_finding(GuardAlert {
            rule: TEST_WEAKENING_RULE,
            kind: "test_skip_added",
            path,
            line: line_no,
            message: format!("Diff adds a skipped/ignored test directive in {path}:{line_no}"),
            action: "Fix the failing behavior or test expectation instead of skipping tests.",
        }));
    }
    if is_vacuous_assertion(trimmed) {
        added.vacuous += 1;
        out.push(guard_finding(GuardAlert {
            rule: TEST_WEAKENING_RULE,
            kind: "vacuous_assertion",
            path,
            line: line_no,
            message: format!("Diff adds a tautological assertion in {path}:{line_no}"),
            action: "Assert real behavioral postconditions instead of constant tautologies.",
        }));
    } else if is_assertion_line(trimmed) {
        added.real += 1;
    }
}

fn check_deleted_assertions(
    file: &ChangedFile,
    added: &AddedAssertionCounts,
    out: &mut Vec<CheckFinding>,
) {
    if file.is_new || !file.has_hunk_data {
        return;
    }
    let removed_real = file
        .removed_lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| {
            !line.is_empty()
                && !is_comment_only_line(line)
                && is_assertion_line(line)
                && !is_vacuous_assertion(line)
        })
        .count();

    if removed_real >= 1 && added.real == 0 && added.vacuous > 0 {
        out.push(guard_finding(GuardAlert {
            rule: TEST_WEAKENING_RULE,
            kind: "assertions_deleted",
            path: &file.path,
            line: 1,
            message: format!(
                "Diff replaces {removed_real} real test assertion(s) with vacuous assertion(s) in {}",
                file.path
            ),
            action: "Preserve or replace behavioral assertions instead of substituting tautologies.",
        }));
        return;
    }

    let net_loss = removed_real.saturating_sub(added.real);
    if net_loss >= 2 {
        let message = if added.real == 0 {
            format!(
                "Diff removes {removed_real} test assertions in {} without adding replacements",
                file.path
            )
        } else {
            format!(
                "Diff removes {removed_real} test assertions while adding only {} real replacement(s) in {} (net loss: {net_loss})",
                added.real, file.path
            )
        };
        out.push(guard_finding(GuardAlert {
            rule: TEST_WEAKENING_RULE,
            kind: "assertions_deleted",
            path: &file.path,
            line: 1,
            message,
            action: "Preserve or replace behavioral assertions instead of deleting test checks.",
        }));
    }
}

fn is_test_skip_line(trimmed: &str) -> bool {
    let unquoted = strip_quoted_literals(trimmed);
    TEST_SKIP_MARKERS
        .iter()
        .any(|marker| unquoted.contains(marker))
}

fn strip_quoted_literals(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        match (escaped, quote, ch) {
            (true, _, _) => escaped = false,
            (false, Some(_), '\\') => escaped = true,
            (false, Some(q), c) if q == c => {
                quote = None;
                out.push(c);
            }
            (false, None, c @ ('"' | '\'' | '`')) => {
                quote = Some(c);
                out.push(c);
            }
            (false, Some(_), _) => {}
            (false, None, c) => out.push(c),
        }
    }
    out
}

fn is_assertion_line(trimmed: &str) -> bool {
    trimmed.starts_with("assert")
        || trimmed.starts_with("Assert.")
        || trimmed.starts_with("require.")
        || trimmed.contains("assert_eq!")
        || trimmed.contains("assert_ne!")
        || trimmed.contains("assert!(")
        || trimmed.contains("expect(")
        || trimmed.contains("self.assert")
        || trimmed.contains("t.Error")
        || trimmed.contains("t.Fatal")
}

#[cfg(test)]
mod tests {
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
        ] {
            assert!(
                is_vacuous_assertion(vacuous),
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
                !is_vacuous_assertion(real),
                "real assertion must not be flagged as vacuous: {real}"
            );
        }
    }

    #[test]
    fn catches_net_assertion_loss_and_vacuous_replacement() {
        let net_loss_file = ChangedFile {
            path: "tests/test_calc.py".into(),
            is_new: false,
            net_lines: -3,
            ranges: Vec::new(),
            added_lines: vec![(2, "    assert result == 42".into())],
            removed_lines: vec![
                "    assert a == 1".into(),
                "    assert b == 2".into(),
                "    assert c == 3".into(),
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
            net_lines: 0,
            ranges: Vec::new(),
            added_lines: vec![(2, "    assert!(true, \"placeholder\");".into())],
            removed_lines: vec!["    assert_eq!(actual, expected);".into()],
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
}
