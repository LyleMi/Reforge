use std::path::Path;

use anyhow::Result;

use super::super::git_diff::ChangedFile;
use super::super::hints::CheckFinding;
use super::super::ratchets::{
    is_comment_only_line, is_test_path, looks_like_rust_char_literal, strip_comments_with_state,
    unignored_changed_files,
};
use super::super::rules::TEST_WEAKENING_RULE;
use super::{GuardAlert, GuardContext, guard_finding};

mod inline_rust;
mod vacuous;
use inline_rust::{
    extract_removed_rust_test_lines, find_rust_inline_test_spans, line_in_spans, line_near_spans,
    removed_lines_contain_rust_test_attr,
};
use vacuous::is_vacuous_assertion;

const LITERAL_TEST_SKIP_MARKERS: &[&str] = &[
    "#[ignore",
    "test.skip(",
    "it.skip(",
    "describe.skip(",
    "test.todo(",
    "it.todo(",
    "xit(",
    "xdescribe(",
    "pytest.skip(",
    "t.Skip(",
    "t.SkipNow(",
];

const WORD_BOUNDARY_SKIP_MARKERS: &[&str] = &[
    "@pytest.mark.skip",
    "@unittest.skip",
    "@Disabled",
    "@Ignore",
];

pub(super) fn evaluate_test_weakening(
    ctx: &GuardContext<'_>,
    out: &mut Vec<CheckFinding>,
) -> Result<()> {
    for file in unignored_changed_files(ctx.config, ctx.scope, ctx.cli_ignore_paths)? {
        if is_test_path(&file.path) {
            check_test_file_weakening(file, out);
        } else if file.path.ends_with(".rs") {
            check_rust_inline_test_weakening(ctx.root, file, out);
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
    let is_rust = file.path.ends_with(".rs");
    if file.is_deleted {
        let removed_real = count_real_assertions(&file.removed_lines, is_rust);
        let message = if removed_real > 0 {
            format!(
                "Diff deletes test file {} (removing {removed_real} test assertion(s))",
                file.path
            )
        } else {
            format!("Diff deletes test file {}", file.path)
        };
        out.push(guard_finding(GuardAlert {
            rule: TEST_WEAKENING_RULE,
            kind: "test_file_deleted",
            path: &file.path,
            line: 1,
            message,
            action: "Do not delete test files to bypass failing tests; fix the implementation or update assertions honestly.",
        }));
        return;
    }
    if !file.has_hunk_data {
        return;
    }
    check_test_hunk_weakening(
        &file.path,
        file.is_new,
        is_rust,
        &file.added_lines,
        &file.removed_lines,
        out,
    );
}

fn check_rust_inline_test_weakening(root: &Path, file: &ChangedFile, out: &mut Vec<CheckFinding>) {
    if !file.has_hunk_data {
        return;
    }
    let test_spans = if file.is_deleted {
        Vec::new()
    } else {
        std::fs::read_to_string(root.join(&file.path))
            .map(|src| find_rust_inline_test_spans(&src))
            .unwrap_or_default()
    };

    let inline_added: Vec<(usize, String)> = file
        .added_lines
        .iter()
        .filter(|(line_no, _)| line_in_spans(*line_no, &test_spans))
        .cloned()
        .collect();

    let mut inline_removed: Vec<(usize, String)> = file
        .removed_lines
        .iter()
        .filter(|(anchor, _)| line_near_spans(*anchor, &test_spans))
        .cloned()
        .collect();

    if inline_removed.is_empty() && removed_lines_contain_rust_test_attr(&file.removed_lines) {
        inline_removed = extract_removed_rust_test_lines(&file.removed_lines);
    }

    if inline_added.is_empty() && inline_removed.is_empty() {
        return;
    }

    check_test_hunk_weakening(
        &file.path,
        file.is_new,
        true,
        &inline_added,
        &inline_removed,
        out,
    );
}

fn check_test_hunk_weakening(
    path: &str,
    is_new: bool,
    is_rust: bool,
    added_lines: &[(usize, String)],
    removed_lines: &[(usize, String)],
    out: &mut Vec<CheckFinding>,
) {
    let mut in_block_comment = false;
    let mut prev_line: Option<usize> = None;
    for (line_no, raw_line) in added_lines {
        if let Some(prev) = prev_line
            && *line_no > prev + 1
        {
            in_block_comment = false;
        }
        prev_line = Some(*line_no);
        let code = strip_comments_with_state(raw_line, is_rust, &mut in_block_comment);
        let trimmed = code.trim();
        if !trimmed.is_empty()
            && !is_comment_only_line(trimmed)
            && is_test_skip_line(trimmed, is_rust)
        {
            out.push(guard_finding(GuardAlert {
                rule: TEST_WEAKENING_RULE,
                kind: "test_skip_added",
                path,
                line: *line_no,
                message: format!("Diff adds a skipped/ignored test directive in {path}:{line_no}"),
                action: "Fix the failing behavior or test expectation instead of skipping tests.",
            }));
        }
    }

    let mut added = AddedAssertionCounts::default();
    for (line_no, stmt) in collect_logical_statements(added_lines, is_rust) {
        if is_vacuous_assertion(&stmt, is_rust) {
            added.vacuous += 1;
            out.push(guard_finding(GuardAlert {
                rule: TEST_WEAKENING_RULE,
                kind: "vacuous_assertion",
                path,
                line: line_no,
                message: format!("Diff adds a tautological assertion in {path}:{line_no}"),
                action: "Assert real behavioral postconditions instead of constant tautologies.",
            }));
        } else if is_assertion_statement(&stmt) {
            added.real += 1;
        }
    }

    check_deleted_assertions(path, is_new, is_rust, removed_lines, &added, out);
}

fn count_real_assertions(lines: &[(usize, String)], is_rust: bool) -> usize {
    collect_logical_statements(lines, is_rust)
        .into_iter()
        .filter(|(_, stmt)| is_assertion_statement(stmt) && !is_vacuous_assertion(stmt, is_rust))
        .count()
}

fn check_deleted_assertions(
    path: &str,
    is_new: bool,
    is_rust: bool,
    removed_lines: &[(usize, String)],
    added: &AddedAssertionCounts,
    out: &mut Vec<CheckFinding>,
) {
    if is_new || removed_lines.is_empty() {
        return;
    }
    let removed_real = count_real_assertions(removed_lines, is_rust);

    if removed_real >= 1 && added.real == 0 && added.vacuous > 0 {
        out.push(guard_finding(GuardAlert {
            rule: TEST_WEAKENING_RULE,
            kind: "assertions_deleted",
            path,
            line: 1,
            message: format!(
                "Diff replaces {removed_real} real test assertion(s) with vacuous assertion(s) in {path}"
            ),
            action: "Preserve or replace behavioral assertions instead of substituting tautologies.",
        }));
        return;
    }

    let net_loss = removed_real.saturating_sub(added.real);
    if net_loss >= 2 {
        let message = if added.real == 0 {
            format!(
                "Diff removes {removed_real} test assertions in {path} without adding replacements"
            )
        } else {
            format!(
                "Diff removes {removed_real} test assertions while adding only {} real replacement(s) in {path} (net loss: {net_loss})",
                added.real
            )
        };
        out.push(guard_finding(GuardAlert {
            rule: TEST_WEAKENING_RULE,
            kind: "assertions_deleted",
            path,
            line: 1,
            message,
            action: "Preserve or replace behavioral assertions instead of deleting test checks.",
        }));
    }
}

fn collect_logical_statements(lines: &[(usize, String)], is_rust: bool) -> Vec<(usize, String)> {
    let mut statements = Vec::new();
    let mut current_start: usize = 0;
    let mut current = String::new();
    let mut paren_depth: usize = 0;
    let mut in_block_comment = false;
    let mut prev_line: Option<usize> = None;

    for (line_no, raw_line) in lines {
        if let Some(prev) = prev_line
            && *line_no > prev + 1
        {
            flush_statement(&mut statements, current_start, &mut current);
            paren_depth = 0;
            in_block_comment = false;
        }
        prev_line = Some(*line_no);

        let code = strip_comments_with_state(raw_line, is_rust, &mut in_block_comment);
        let trimmed = code.trim();
        if trimmed.is_empty() || is_comment_only_line(trimmed) {
            continue;
        }

        let continues_prev = !current.is_empty()
            && (paren_depth > 0
                || current.ends_with('\\')
                || (trimmed.starts_with('.') && current.contains("expect(")));

        if continues_prev {
            if current.ends_with('\\') {
                current.pop();
            }
            current.push(' ');
            current.push_str(trimmed);
        } else {
            flush_statement(&mut statements, current_start, &mut current);
            paren_depth = 0;
            current_start = *line_no;
            current.push_str(trimmed);
        }
        paren_depth = update_delimiter_depth(paren_depth, trimmed, is_rust);
    }
    flush_statement(&mut statements, current_start, &mut current);
    statements
}

fn flush_statement(out: &mut Vec<(usize, String)>, start_line: usize, current: &mut String) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        out.push((start_line, trimmed.to_string()));
    }
    current.clear();
}

fn update_delimiter_depth(mut depth: usize, code: &str, is_rust: bool) -> usize {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let chars: Vec<char> = code.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '"' | '`') {
            quote = Some(ch);
            continue;
        }
        if ch == '\'' {
            let tail: String = chars[idx..].iter().collect();
            if !is_rust || looks_like_rust_char_literal(&tail) {
                quote = Some('\'');
            }
            continue;
        }
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            '{' => depth = 0,
            _ => {}
        }
    }
    depth
}

fn is_test_skip_line(trimmed: &str, is_rust: bool) -> bool {
    let unquoted = strip_quoted_literals(trimmed, is_rust);
    if LITERAL_TEST_SKIP_MARKERS
        .iter()
        .any(|marker| unquoted.contains(marker))
        || WORD_BOUNDARY_SKIP_MARKERS
            .iter()
            .any(|marker| contains_word_boundary_marker(&unquoted, marker))
    {
        return true;
    }
    let compact: String = unquoted.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains("[Fact(Skip=")
        || compact.contains("[Theory(Skip=")
        || compact.contains("#[cfg(any())]")
        || compact.contains("#[cfg(false)]")
}

fn contains_word_boundary_marker(haystack: &str, marker: &str) -> bool {
    let mut search_from = 0;
    while let Some(offset) = haystack[search_from..].find(marker) {
        let end = search_from + offset + marker.len();
        let next_char = haystack[end..].chars().next();
        if !next_char.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
            return true;
        }
        search_from = end;
    }
    false
}

fn strip_quoted_literals(line: &str, is_rust: bool) -> String {
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let chars: Vec<char> = line.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        match (escaped, quote, ch) {
            (true, _, _) => escaped = false,
            (false, Some(_), '\\') => escaped = true,
            (false, Some(q), c) if q == c => {
                quote = None;
                out.push(c);
            }
            (false, None, c @ ('"' | '`')) => {
                quote = Some(c);
                out.push(c);
            }
            (false, None, '\'') => {
                let tail: String = chars[idx..].iter().collect();
                let is_lifetime = (is_rust && !looks_like_rust_char_literal(&tail))
                    || looks_like_rust_lifetime(&chars, idx);
                if !is_lifetime {
                    quote = Some('\'');
                }
                out.push('\'');
            }
            (false, Some(_), _) => {}
            (false, None, c) => out.push(c),
        }
    }
    out
}

pub(super) fn looks_like_rust_lifetime(chars: &[char], quote_idx: usize) -> bool {
    let Some(&next) = chars.get(quote_idx + 1) else {
        return false;
    };
    if !(next.is_ascii_alphabetic() || next == '_') || chars.get(quote_idx + 2) == Some(&'\'') {
        return false;
    }
    let prev = chars[..quote_idx]
        .iter()
        .rev()
        .copied()
        .find(|c| !c.is_whitespace());
    if matches!(prev, Some('&' | '<' | '+' | ':')) {
        return true;
    }
    let mut end = quote_idx + 1;
    while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
        end += 1;
    }
    let ident: String = chars[quote_idx + 1..end].iter().collect();
    ident == "static" || !chars[end..].contains(&'\'')
}

fn is_assertion_statement(trimmed: &str) -> bool {
    trimmed.starts_with("assert")
        || trimmed.starts_with("Assert.")
        || trimmed.starts_with("require.")
        || trimmed.contains("assert_eq!")
        || trimmed.contains("assert_ne!")
        || trimmed.contains("assert!(")
        || trimmed.contains("assert! (")
        || trimmed.contains("debug_assert")
        || trimmed.contains("expect(")
        || trimmed.contains("self.assert")
        || trimmed.contains("t.Error")
        || trimmed.contains("t.Fatal")
}

#[cfg(test)]
mod tests;
