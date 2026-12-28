use crate::detectors::facts::context::is_outside_quotes;

use super::multi_lang::is_vacuous_word;

const RUST_BLANKET_LINTS: &[&str] = &[
    "warnings",
    "clippy::all",
    "clippy::pedantic",
    "clippy::nursery",
    "clippy::restriction",
    "clippy::style",
    "clippy::complexity",
    "clippy::perf",
    "clippy::correctness",
    "clippy::suspicious",
    "unused",
];

const RUST_UNREASONED_ALLOW_LINTS: &[&str] = &[
    "dead_code",
    "unused_variables",
    "unused_imports",
    "unused_mut",
    "unused_must_use",
    "unused_results",
    "unreachable_code",
    "deprecated",
    "clippy::too_many_arguments",
    "clippy::cognitive_complexity",
    "clippy::too_many_lines",
    "clippy::type_complexity",
    "clippy::unwrap_used",
    "clippy::expect_used",
    "clippy::panic",
    "clippy::let_underscore_must_use",
    "clippy::result_unit_err",
];

pub(super) fn detect_unreasoned_waiver(lines: &[&str], index: usize) -> Option<String> {
    let trimmed = lines[index].trim();
    if trimmed.starts_with(['"', '\'']) {
        return None;
    }
    detect_rust_allow_waiver(lines, index, trimmed)
        .or_else(|| detect_suppress_warnings(lines, index, trimmed))
        .or_else(|| detect_pragma_warning_disable(trimmed))
        .or_else(|| detect_slash_comment_waiver(trimmed))
        .or_else(|| detect_hash_comment_waiver(trimmed))
}

fn has_preceding_rationale_comment(lines: &[&str], index: usize) -> bool {
    let mut cursor = index;
    let mut saw_comment = false;
    while cursor > 0 {
        cursor -= 1;
        let prev = lines[cursor].trim();
        if prev.is_empty() {
            break;
        }
        if let Some(body) = prev.strip_prefix("//") {
            saw_comment = true;
            if has_substantive_waiver_reason(body) {
                return true;
            }
            continue;
        }
        if let Some(body) = prev.strip_prefix("/*") {
            saw_comment = true;
            let body = body.trim_end_matches("*/");
            if has_substantive_waiver_reason(body) {
                return true;
            }
            continue;
        }
        if prev.starts_with('*') {
            saw_comment = true;
            let body = prev.trim_start_matches('*').trim_end_matches("*/");
            if has_substantive_waiver_reason(body) {
                return true;
            }
            continue;
        }
        if prev.starts_with("#[") || prev.starts_with('@') {
            // Skip stacked attributes/annotations to check comment directly above them.
            if !saw_comment {
                continue;
            }
        }
        break;
    }
    false
}

fn detect_rust_allow_waiver(lines: &[&str], index: usize, trimmed: &str) -> Option<String> {
    for (idx, _) in trimmed.match_indices('#') {
        if !is_outside_quotes(trimmed, idx) {
            continue;
        }
        if let Some(msg) = check_rust_allow_attr(lines, index, &trimmed[idx + 1..]) {
            return Some(msg);
        }
    }
    None
}

fn check_rust_allow_attr(lines: &[&str], index: usize, after_hash: &str) -> Option<String> {
    let trimmed = after_hash.trim_start();
    let (prefix, after_bang) = match trimmed.strip_prefix('!') {
        Some(tail) => ("#!", tail.trim_start()),
        None => ("#", trimmed),
    };
    let after_lparen = after_bang
        .strip_prefix('[')?
        .trim_start()
        .strip_prefix("allow")?
        .trim_start()
        .strip_prefix('(')?;
    let (lint_list, after_paren) = split_balanced_paren(after_lparen)?;
    let after_rbracket = after_paren.trim_start().strip_prefix(']')?;
    if has_rust_reason_arg(lint_list)
        || has_substantive_waiver_reason(after_rbracket)
        || has_preceding_rationale_comment(lines, index)
    {
        return None;
    }
    for item in lint_list.split(',') {
        let compact: String = item.chars().filter(|ch| !ch.is_whitespace()).collect();
        if compact.starts_with("reason=") {
            continue;
        }
        if compact == "clippy::all" {
            return Some(format!(
                "blanket `{prefix}[allow(clippy::all)]` suppresses all lints without scoping or substantive reason"
            ));
        }
        if compact == "warnings" {
            return Some(format!(
                "blanket `{prefix}[allow(warnings)]` suppresses all compiler warnings without substantive reason"
            ));
        }
        if RUST_BLANKET_LINTS.contains(&compact.as_str()) {
            return Some(format!(
                "blanket `{prefix}[allow({compact})]` suppresses lints without substantive reason"
            ));
        }
        if RUST_UNREASONED_ALLOW_LINTS.contains(&compact.as_str()) {
            return Some(format!(
                "unreasoned `{prefix}[allow({compact})]` suppresses lint without substantive reason"
            ));
        }
    }
    None
}

fn split_balanced_paren(after_lparen: &str) -> Option<(&str, &str)> {
    let mut depth = 1usize;
    let mut quote: Option<u8> = None;
    let bytes = after_lparen.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(_) if b == b'\\' => {
                i += 2;
                continue;
            }
            Some(q) if b == q => quote = None,
            None if b == b'"' => quote = Some(b),
            None if b == b'(' => depth += 1,
            None if b == b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&after_lparen[..i], &after_lparen[i + 1..]));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn has_rust_reason_arg(lint_list: &str) -> bool {
    let Some(pos) = lint_list.find("reason") else {
        return false;
    };
    let after = lint_list[pos + "reason".len()..].trim_start();
    let Some(rhs) = after.strip_prefix('=') else {
        return false;
    };
    let Some(reason) = crate::detectors::facts::context::first_quoted_literal(rhs) else {
        return false;
    };
    has_substantive_waiver_reason(&reason)
}

fn detect_suppress_warnings(lines: &[&str], index: usize, trimmed: &str) -> Option<String> {
    let idx = trimmed.find("@SuppressWarnings")?;
    if !is_outside_quotes(trimmed, idx) {
        return None;
    }
    let after_name = &trimmed[idx + "@SuppressWarnings".len()..];
    if after_name
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    let (arg_inside, trailing) = match after_name.trim_start().strip_prefix('(') {
        Some(rest) => rest.split_once(')').unwrap_or((rest, "")),
        None => ("", after_name),
    };
    if has_substantive_waiver_reason(trailing) || has_preceding_rationale_comment(lines, index) {
        return None;
    }
    let is_blanket = arg_inside.trim().is_empty()
        || crate::detectors::facts::context::quoted_literals(arg_inside)
            .iter()
            .any(|lit| lit.eq_ignore_ascii_case("all"));
    if is_blanket {
        return Some(
            "blanket `@SuppressWarnings` suppresses all compiler/analyzer warnings without substantive justification"
                .to_string(),
        );
    }
    Some(
        "`@SuppressWarnings` suppresses compiler/analyzer warnings without substantive justification"
            .to_string(),
    )
}

fn detect_pragma_warning_disable(trimmed: &str) -> Option<String> {
    let idx = trimmed.find('#')?;
    if !is_outside_quotes(trimmed, idx) {
        return None;
    }
    let after_hash = trimmed[idx + 1..].trim_start();
    let after_pragma = strip_keyword_prefix(after_hash, "pragma")?;
    let after_warning = strip_keyword_prefix(after_pragma.trim_start(), "warning")?;
    let after_disable = strip_keyword_prefix(after_warning.trim_start(), "disable")?;

    let (code_part, comment_part) = split_slash_comment(after_disable);
    if has_pragma_warning_code(code_part) || has_substantive_waiver_reason(comment_part) {
        return None;
    }
    Some(
        "`#pragma warning disable` suppresses warnings without a specific warning code or substantive reason"
            .to_string(),
    )
}

fn has_pragma_warning_code(code_part: &str) -> bool {
    code_part
        .split([',', ' ', '\t'])
        .map(str::trim)
        .filter(|tok| !tok.is_empty())
        .any(|tok| {
            tok.chars().all(|ch| ch.is_ascii_digit())
                || (tok.len() >= 3
                    && tok.chars().take(2).all(|ch| ch.is_ascii_alphabetic())
                    && tok.chars().any(|ch| ch.is_ascii_digit()))
        })
}

fn detect_slash_comment_waiver(trimmed: &str) -> Option<String> {
    for (idx, body) in find_comment_bodies(trimmed, &["//", "/*"]) {
        if !is_outside_quotes(trimmed, idx) {
            continue;
        }
        if let Some(decision) = check_slash_waiver_body(body.trim_start()) {
            return decision;
        }
    }
    None
}

fn check_slash_waiver_body(body: &str) -> Option<Option<String>> {
    if let Some(after) = strip_keyword_prefix(body, "eslint-disable-next-line") {
        let msg = (!has_eslint_rule_or_reason(after)).then(|| {
            "bare `eslint-disable-next-line` lacks a rule name or substantive reason".to_string()
        });
        return Some(msg);
    }
    if let Some(after) = strip_keyword_prefix(body, "eslint-disable") {
        let msg = (!has_eslint_rule_or_reason(after))
            .then(|| "bare `eslint-disable` lacks a rule name or substantive reason".to_string());
        return Some(msg);
    }
    if let Some(after) = strip_keyword_prefix(body, "nolint") {
        let msg = (!has_nolint_scope_or_reason(after)).then(|| {
            "bare `//nolint` suppresses Go linters without specifying a linter or substantive reason"
                .to_string()
        });
        return Some(msg);
    }
    check_ts_directive_waiver(body)
}

fn check_ts_directive_waiver(body: &str) -> Option<Option<String>> {
    const TS_DIRECTIVES: &[(&str, &str)] = &[
        (
            "@ts-ignore",
            "`@ts-ignore` lacks a substantive explanation; prefer `@ts-expect-error` with reason",
        ),
        (
            "@ts-expect-error",
            "`@ts-expect-error` lacks a substantive explanation",
        ),
        (
            "@ts-nocheck",
            "`@ts-nocheck` disables type checking for the whole file without substantive reason",
        ),
    ];
    for &(directive, message) in TS_DIRECTIVES {
        if let Some(after) = strip_keyword_prefix(body, directive) {
            let msg = (!has_substantive_waiver_reason(after)).then(|| message.to_string());
            return Some(msg);
        }
    }
    None
}

fn detect_hash_comment_waiver(trimmed: &str) -> Option<String> {
    for (idx, body) in find_comment_bodies(trimmed, &["#"]) {
        if !is_outside_quotes(trimmed, idx) {
            continue;
        }
        if let Some(decision) = check_hash_waiver_body(body.trim_start()) {
            return decision;
        }
    }
    None
}

fn check_hash_waiver_body(body: &str) -> Option<Option<String>> {
    if let Some(after) = strip_keyword_prefix(body, "noqa") {
        let msg = (!has_noqa_code_or_reason(after)).then(|| {
            "bare `# noqa` suppression lacks a rule code or substantive reason".to_string()
        });
        return Some(msg);
    }
    if let Some(after) = strip_colon_directive(body, "type", "ignore") {
        let msg = (!has_type_ignore_code_or_reason(after)).then(|| {
            "bare `# type: ignore` lacks an error code or substantive justification".to_string()
        });
        return Some(msg);
    }
    if let Some(after) = strip_colon_directive(body, "pylint", "disable") {
        let msg = (!has_pylint_rule_or_reason(after)).then(|| {
            "bare `# pylint: disable` suppression lacks a rule code or substantive reason"
                .to_string()
        });
        return Some(msg);
    }
    if let Some(after) = strip_colon_directive(body, "mypy", "ignore-errors") {
        let msg = (!has_substantive_waiver_reason(after)).then(|| {
            "`# mypy: ignore-errors` disables type checking for the whole file without substantive reason"
                .to_string()
        });
        return Some(msg);
    }
    None
}

fn find_comment_bodies<'a>(line: &'a str, prefixes: &[&str]) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    for prefix in prefixes {
        for (idx, _) in line.match_indices(prefix) {
            out.push((idx, &line[idx + prefix.len()..]));
        }
    }
    out.sort_by_key(|(idx, _)| *idx);
    out
}

fn strip_keyword_prefix<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(keyword)?;
    if rest
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return None;
    }
    Some(rest)
}

fn strip_colon_directive<'a>(text: &'a str, tool: &str, action: &str) -> Option<&'a str> {
    let after_tool = strip_keyword_prefix(text, tool)?;
    let after_colon = after_tool.trim_start().strip_prefix(':')?;
    strip_keyword_prefix(after_colon.trim_start(), action)
}

fn split_slash_comment(text: &str) -> (&str, &str) {
    if let Some((code, comment)) = text.split_once("//") {
        (code, comment)
    } else if let Some((code, comment)) = text.split_once("/*") {
        (code, comment)
    } else {
        (text, "")
    }
}

fn has_noqa_code_or_reason(after: &str) -> bool {
    let trimmed = after.trim_start();
    if let Some(rest) = trimmed.strip_prefix(':') {
        let code_tok = rest
            .trim_start()
            .split(|ch: char| ch.is_whitespace() || ch == ',' || ch == ';')
            .next()
            .unwrap_or("");
        if code_tok.len() >= 2
            && code_tok
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_uppercase())
            && code_tok.chars().any(|ch| ch.is_ascii_digit())
        {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

fn has_type_ignore_code_or_reason(after: &str) -> bool {
    let trimmed = after.trim_start();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((inside, _)) = rest.split_once(']')
    {
        let code = inside.trim();
        if !code.is_empty() && !code.eq_ignore_ascii_case("all") {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

fn has_pylint_rule_or_reason(after: &str) -> bool {
    let trimmed = after.trim_start();
    if let Some(rest) = trimmed
        .strip_prefix('=')
        .or_else(|| trimmed.strip_prefix(':'))
    {
        let tok = rest
            .trim_start()
            .split(|ch: char| ch.is_whitespace() || ch == ',')
            .next()
            .unwrap_or("");
        if is_specific_pylint_code(tok) {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

fn is_specific_pylint_code(tok: &str) -> bool {
    if tok.is_empty() || tok.eq_ignore_ascii_case("all") {
        return false;
    }
    tok.contains('-')
        || (tok.len() >= 4
            && tok
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphabetic())
            && tok.chars().any(|ch| ch.is_ascii_digit()))
}

fn has_eslint_rule_or_reason(after: &str) -> bool {
    let cleaned = after.trim().trim_end_matches("*/").trim();
    if let Some(first) = cleaned.split_whitespace().next() {
        let rule = first.trim_end_matches(',');
        if (rule.contains('-') || rule.contains('/'))
            && rule.len() >= 4
            && rule.chars().any(|ch| ch.is_ascii_alphabetic())
            && !rule.starts_with("--")
        {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

fn has_nolint_scope_or_reason(after: &str) -> bool {
    let trimmed = after.trim_start();
    if let Some(rest) = trimmed.strip_prefix(':') {
        let linter = rest
            .trim_start()
            .split(|ch: char| ch.is_whitespace() || ch == ',' || ch == '/')
            .next()
            .unwrap_or("");
        if linter.len() >= 2
            && !linter.eq_ignore_ascii_case("all")
            && !is_vacuous_word(linter)
            && linter
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
        {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

/// Requires at least 3 meaningful (non-vacuous) words so bare waivers or
/// arbitrary 1-2 word excuses (`fix later`, `ok now`, `foo bar`) are rejected.
fn has_substantive_waiver_reason(after: &str) -> bool {
    let cleaned = after
        .trim()
        .trim_end_matches("*/")
        .trim_start_matches([':', '=', '-', '#', '/', ';', ','])
        .trim();
    if cleaned.is_empty() {
        return false;
    }
    let substantive_count = cleaned
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
        .filter(|word| {
            word.len() >= 2
                && word.chars().any(|ch| ch.is_ascii_alphabetic())
                && !is_vacuous_word(word)
        })
        .count();
    substantive_count >= 3
}
