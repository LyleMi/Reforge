use anyhow::Result;

use super::super::TEST_WEAKENING_RULE;
use super::super::git_diff::ChangedFile;
use super::super::hints::CheckFinding;
use super::super::ratchets::{is_comment_only_line, is_test_path, unignored_changed_files};
use super::{GuardAlert, GuardContext, guard_finding};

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

const VACUOUS_ASSERTIONS: &[&str] = &[
    "assert!(true)",
    "assert_eq!(true,true)",
    "assert_eq!(1,1)",
    "asserttrue",
    "expect(true).tobe(true)",
    "expect(true).toequal(true)",
    "expect(1).tobe(1)",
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

fn check_test_file_weakening(file: &ChangedFile, out: &mut Vec<CheckFinding>) {
    let mut added_assertions = 0usize;
    for (line_no, raw_line) in &file.added_lines {
        if check_test_added_line(&file.path, *line_no, raw_line, out) {
            added_assertions += 1;
        }
    }
    check_deleted_assertions(file, added_assertions, out);
}

fn check_test_added_line(
    path: &str,
    line_no: usize,
    raw_line: &str,
    out: &mut Vec<CheckFinding>,
) -> bool {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() || is_comment_only_line(trimmed) {
        return false;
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
        out.push(guard_finding(GuardAlert {
            rule: TEST_WEAKENING_RULE,
            kind: "vacuous_assertion",
            path,
            line: line_no,
            message: format!("Diff adds a tautological assertion in {path}:{line_no}"),
            action: "Assert real behavioral postconditions instead of constant tautologies.",
        }));
    }
    is_assertion_line(trimmed)
}

fn check_deleted_assertions(
    file: &ChangedFile,
    added_assertions: usize,
    out: &mut Vec<CheckFinding>,
) {
    if file.is_new || !file.has_hunk_data || added_assertions > 0 {
        return;
    }
    let removed_assertions = file
        .removed_lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty() && !is_comment_only_line(line) && is_assertion_line(line))
        .count();
    if removed_assertions >= 2 {
        out.push(guard_finding(GuardAlert {
            rule: TEST_WEAKENING_RULE,
            kind: "assertions_deleted",
            path: &file.path,
            line: 1,
            message: format!(
                "Diff removes {removed_assertions} test assertions in {} without adding replacements",
                file.path
            ),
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

fn is_vacuous_assertion(trimmed: &str) -> bool {
    let compact: String = trimmed
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != ';')
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    VACUOUS_ASSERTIONS.iter().any(|pattern| compact == *pattern)
}

fn is_assertion_line(trimmed: &str) -> bool {
    trimmed.starts_with("assert")
        || trimmed.contains("assert_eq!")
        || trimmed.contains("assert_ne!")
        || trimmed.contains("assert!(")
        || trimmed.contains("expect(")
        || trimmed.contains("self.assert")
        || trimmed.contains("t.Error")
        || trimmed.contains("t.Fatal")
}
