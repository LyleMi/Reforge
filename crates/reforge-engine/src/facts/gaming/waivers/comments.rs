use crate::facts::context::collect_file_comments;
use crate::index::ParsedSourceFile;
use crate::lang::{LanguageFamily, clean_block_comment_line, collect_comment_nodes};

use super::super::{
    GamingFinding, GamingKind, has_preceding_comment, is_vacuous_word, push_gaming,
};
use super::{WaiverCheck, has_substantive_waiver_reason, strip_kw};

const ESLINT_SINGLE_WORD_RULES: &[&str] = &[
    "camelcase",
    "complexity",
    "curly",
    "eqeqeq",
    "eval",
    "indent",
    "quotes",
    "radix",
    "semi",
    "strict",
    "yoda",
];

pub(in crate::facts::gaming) fn extract_comment_waivers(
    path: &str,
    parsed: &ParsedSourceFile,
    source: &str,
    out: &mut Vec<GamingFinding>,
) {
    let mut lazy_comments = None;
    for comment_node in collect_comment_nodes(&parsed.tree) {
        let Ok(raw) = comment_node.utf8_text(source.as_bytes()) else {
            continue;
        };
        let start_line = comment_node.start_position().row + 1;
        let is_c_block = raw.trim_start().starts_with("/*");
        for (offset, line) in raw.lines().enumerate() {
            let msg = match parsed.family {
                LanguageFamily::Python => {
                    check_comment_runs(line, b'#', 1, false, check_python_waiver)
                }
                LanguageFamily::Go | LanguageFamily::JavaScriptTypeScript if is_c_block => {
                    let cleaned = clean_block_comment_line(line, true);
                    (!cleaned.is_empty())
                        .then(|| check_slash_waiver(parsed.family, &cleaned).into_reason())
                        .flatten()
                }
                LanguageFamily::Go | LanguageFamily::JavaScriptTypeScript => {
                    check_comment_runs(line, b'/', 2, true, |body| {
                        check_slash_waiver(parsed.family, body)
                    })
                }
                _ => None,
            };
            if let Some(reason) = msg {
                let line_no = start_line + offset;
                let map = lazy_comments.get_or_insert_with(|| collect_file_comments(parsed, &[]));
                if has_preceding_comment(line_no, map, None, |text| {
                    let trimmed = text.trim();
                    !is_waiver_directive(parsed.family, trimmed)
                        && has_substantive_waiver_reason(trimmed)
                }) {
                    continue;
                }
                push_gaming(out, GamingKind::UnreasonedWaiver, path, line_no, reason);
            }
        }
    }
}

fn is_waiver_directive(family: LanguageFamily, body: &str) -> bool {
    match family {
        LanguageFamily::Python => check_python_waiver(body).is_directive(),
        LanguageFamily::Go | LanguageFamily::JavaScriptTypeScript => {
            check_slash_waiver(family, body).is_directive()
        }
        _ => false,
    }
}

fn check_comment_runs(
    line: &str,
    marker: u8,
    min_run: usize,
    skip_after_colon: bool,
    mut check_body: impl FnMut(&str) -> WaiverCheck,
) -> Option<String> {
    let bytes = line.as_bytes();
    let mut idx = 0usize;
    while idx + min_run <= bytes.len() {
        let starts_run = bytes[idx..idx + min_run].iter().all(|&b| b == marker)
            && (idx == 0
                || (bytes[idx - 1] != marker && (!skip_after_colon || bytes[idx - 1] != b':')));
        if starts_run {
            let mut after = idx + min_run;
            while after < bytes.len() && bytes[after] == marker {
                after += 1;
            }
            if let Some(reason) = check_body(line[after..].trim()).into_reason() {
                return Some(reason);
            }
            idx = after;
        } else {
            idx += 1;
        }
    }
    None
}

fn check_slash_waiver(family: LanguageFamily, body: &str) -> WaiverCheck {
    match family {
        LanguageFamily::Go => {
            let Some(after) = strip_kw(body, "nolint", false) else {
                return WaiverCheck::NotDirective;
            };
            WaiverCheck::from_condition(has_nolint_scope_or_reason(after), || {
                "bare `//nolint` suppresses Go linters without specifying a linter or substantive reason".into()
            })
        }
        LanguageFamily::JavaScriptTypeScript => {
            for dir in [
                "eslint-disable-next-line",
                "eslint-disable-line",
                "eslint-disable",
            ] {
                if let Some(after) = strip_kw(body, dir, false) {
                    return WaiverCheck::from_condition(has_eslint_rule_or_reason(after), || {
                        format!("bare `{dir}` lacks a rule name or substantive reason")
                    });
                }
            }
            for &(dir, msg) in &[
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
            ] {
                if let Some(after) = strip_kw(body, dir, false) {
                    return WaiverCheck::from_condition(
                        has_substantive_waiver_reason(after),
                        || msg.into(),
                    );
                }
            }
            WaiverCheck::NotDirective
        }
        _ => WaiverCheck::NotDirective,
    }
}

fn check_python_waiver(body: &str) -> WaiverCheck {
    if let Some(after) = strip_kw(body, "noqa", true) {
        let ok = after.trim_start().strip_prefix(':').is_some_and(|rest| {
            let tok = rest
                .trim_start()
                .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
                .next()
                .unwrap_or("");
            tok.len() >= 2
                && tok.as_bytes()[0].is_ascii_uppercase()
                && tok.chars().any(|c| c.is_ascii_digit())
        }) || has_substantive_waiver_reason(after);
        return WaiverCheck::from_condition(ok, || {
            "bare `# noqa` suppression lacks a rule code or substantive reason".into()
        });
    }
    if let Some(after) = strip_colon_directive(body, "type", "ignore") {
        let ok = after
            .trim_start()
            .strip_prefix('[')
            .and_then(|r| r.split_once(']'))
            .is_some_and(|(code, _)| {
                let c = code.trim();
                !c.is_empty() && !c.eq_ignore_ascii_case("all")
            })
            || has_substantive_waiver_reason(after);
        return WaiverCheck::from_condition(ok, || {
            "bare `# type: ignore` lacks an error code or substantive justification".into()
        });
    }
    if let Some(after) = strip_colon_directive(body, "pylint", "disable") {
        let ok = after
            .trim_start()
            .strip_prefix('=')
            .or_else(|| after.trim_start().strip_prefix(':'))
            .is_some_and(|rest| {
                let tok = rest
                    .trim_start()
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .next()
                    .unwrap_or("");
                !tok.is_empty()
                    && !tok.eq_ignore_ascii_case("all")
                    && (tok.contains('-')
                        || (tok.len() >= 4
                            && tok.as_bytes()[0].is_ascii_alphabetic()
                            && tok.chars().any(|c| c.is_ascii_digit())))
            })
            || has_substantive_waiver_reason(after);
        return WaiverCheck::from_condition(ok, || {
            "bare `# pylint: disable` suppression lacks a rule code or substantive reason".into()
        });
    }
    if let Some(after) = strip_colon_directive(body, "mypy", "ignore-errors") {
        return WaiverCheck::from_condition(has_substantive_waiver_reason(after), || {
            "`# mypy: ignore-errors` disables type checking for the whole file without substantive reason".into()
        });
    }
    WaiverCheck::NotDirective
}

fn strip_colon_directive<'a>(text: &'a str, tool: &str, action: &str) -> Option<&'a str> {
    let rest = strip_kw(text, tool, false)?
        .trim_start()
        .strip_prefix(':')?;
    strip_kw(rest.trim_start(), action, false)
}

fn has_eslint_rule_or_reason(after: &str) -> bool {
    if let Some(first) = after.split_whitespace().next() {
        let rule = first.trim_end_matches(',');
        if ESLINT_SINGLE_WORD_RULES.contains(&rule)
            || ((rule.contains('-') || rule.contains('/'))
                && rule.len() >= 4
                && rule.chars().any(|c| c.is_ascii_alphabetic())
                && !rule.starts_with("--"))
        {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}

fn has_nolint_scope_or_reason(after: &str) -> bool {
    if let Some(rest) = after.trim_start().strip_prefix(':') {
        let linter = rest
            .trim_start()
            .split(|c: char| c.is_whitespace() || c == ',' || c == '/')
            .next()
            .unwrap_or("");
        if linter.len() >= 2
            && !linter.eq_ignore_ascii_case("all")
            && !is_vacuous_word(linter)
            && linter
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        {
            return true;
        }
    }
    has_substantive_waiver_reason(after)
}
