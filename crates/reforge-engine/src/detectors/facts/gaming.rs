use crate::lang::{LanguageFamily, adapter_for_path};

use super::FileContext;

mod js_catch;
mod multi_lang;
mod wrappers;

use multi_lang::{is_substantive_comment, is_vacuous_word};
pub(crate) use wrappers::extract_trivial_wrappers;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum GamingKind {
    LineGolf,
    UnreasonedWaiver,
    SilentSwallow,
    TrivialWrapper,
    FragmentedSplit,
}

impl GamingKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::LineGolf => "line_golf",
            Self::UnreasonedWaiver => "unreasoned_waiver",
            Self::SilentSwallow => "silent_swallow",
            Self::TrivialWrapper => "trivial_wrapper",
            Self::FragmentedSplit => "fragmented_split",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct GamingFinding {
    pub(crate) kind: GamingKind,
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) symbol: Option<String>,
    pub(crate) message: String,
}

pub(crate) fn extract_file_gaming(ctx: &FileContext<'_>, out: &mut Vec<GamingFinding>) {
    let family = adapter_for_path(&ctx.source.path).map(|adapter| adapter.family);
    let mut in_multiline_str = false;

    for (index, raw_line) in ctx.lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if super::advance_triple_quote_line(trimmed, &mut in_multiline_str) || trimmed.is_empty() {
            continue;
        }
        scan_gaming_line(ctx, family, index, trimmed, out);
    }
}

fn scan_gaming_line(
    ctx: &FileContext<'_>,
    family: Option<LanguageFamily>,
    index: usize,
    trimmed: &str,
    out: &mut Vec<GamingFinding>,
) {
    let line_no = index + 1;
    if let Some(reason) = detect_unreasoned_waiver(trimmed) {
        push_gaming(out, GamingKind::UnreasonedWaiver, ctx.path, line_no, reason);
    }
    let Some(lang) = family else {
        return;
    };
    if let Some(msg) = detect_line_golf_for_family(lang, trimmed) {
        push_gaming(out, GamingKind::LineGolf, ctx.path, line_no, msg);
    }
    if let Some(msg) = detect_silent_swallow_for_family(lang, &ctx.lines, index) {
        push_gaming(out, GamingKind::SilentSwallow, ctx.path, line_no, msg);
    }
}

fn detect_line_golf_for_family(lang: LanguageFamily, trimmed: &str) -> Option<String> {
    match lang {
        LanguageFamily::Python => detect_python_line_golf(trimmed),
        LanguageFamily::Bash | LanguageFamily::PowerShell => None,
        other => multi_lang::detect_code_line_golf(other, trimmed),
    }
}

fn detect_silent_swallow_for_family(
    lang: LanguageFamily,
    lines: &[&str],
    index: usize,
) -> Option<String> {
    match lang {
        LanguageFamily::Python => detect_python_silent_swallow(lines, index),
        LanguageFamily::JavaScriptTypeScript => js_catch::detect_js_silent_swallow(lines, index),
        LanguageFamily::Rust => multi_lang::detect_rust_silent_swallow(lines, index),
        _ => None,
    }
}

fn push_gaming(
    out: &mut Vec<GamingFinding>,
    kind: GamingKind,
    path: &str,
    line: usize,
    message: String,
) {
    out.push(GamingFinding {
        kind,
        path: path.to_string(),
        line,
        symbol: None,
        message,
    });
}

const WAIVER_MARKERS: &[(&str, &str)] = &[
    (
        "# noqa",
        "bare `# noqa` suppression lacks a rule code or reason",
    ),
    (
        "# type: ignore",
        "bare `# type: ignore` lacks an error code or justification",
    ),
    (
        "# pylint: disable",
        "bare `# pylint: disable` suppression lacks a rule code",
    ),
    (
        "# mypy: ignore-errors",
        "`# mypy: ignore-errors` disables type checking for the whole file without reason",
    ),
    (
        "// eslint-disable-next-line",
        "bare `eslint-disable-next-line` lacks a rule name",
    ),
    (
        "// eslint-disable",
        "bare `eslint-disable` lacks a rule name",
    ),
    (
        "/* eslint-disable",
        "bare `eslint-disable` block lacks a rule name",
    ),
    (
        "// @ts-ignore",
        "`@ts-ignore` lacks an explanation; prefer `@ts-expect-error` with reason",
    ),
    (
        "// @ts-expect-error",
        "`@ts-expect-error` lacks a substantive explanation",
    ),
    (
        "// @ts-nocheck",
        "`@ts-nocheck` disables type checking for the whole file without reason",
    ),
    (
        "#[allow(clippy::all)]",
        "blanket `#[allow(clippy::all)]` suppresses all lints without scoping or reason",
    ),
    (
        "#[allow(warnings)]",
        "blanket `#[allow(warnings)]` suppresses all compiler warnings without reason",
    ),
];

fn detect_unreasoned_waiver(trimmed: &str) -> Option<String> {
    if trimmed.starts_with(['"', '\'']) {
        return None;
    }
    for (marker, label) in WAIVER_MARKERS {
        let Some(pos) = trimmed.find(marker) else {
            continue;
        };
        if !super::is_outside_quotes(trimmed, pos) {
            continue;
        }
        let after = &trimmed[pos + marker.len()..];
        if waiver_tail_is_unreasoned(after) {
            return Some((*label).to_string());
        }
    }
    None
}

fn waiver_tail_is_unreasoned(after: &str) -> bool {
    let cleaned = after
        .trim()
        .trim_end_matches("*/")
        .trim_start_matches([':', '=', '-', '#', '/'])
        .trim();
    if cleaned.is_empty() {
        return true;
    }
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    words.len() == 1 && is_vacuous_word(words[0])
}

fn detect_python_line_golf(trimmed: &str) -> Option<String> {
    if trimmed.starts_with('#') {
        return None;
    }
    let unquoted = strip_strings_and_hash_comment(trimmed);
    if (unquoted.starts_with("def ") || unquoted.starts_with("async def "))
        && let Some((_, after_params)) = unquoted.rsplit_once(')')
        && let Some((_, body)) = after_params.split_once(':')
    {
        let body = body.trim();
        if !body.is_empty()
            && !matches!(body, "..." | "pass")
            && (body.contains(';') || body.len() > 48)
        {
            return Some(
                "single-line Python function packs executable logic on the declaration line"
                    .to_string(),
            );
        }
    }
    let statements = unquoted
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .count();
    if statements >= 2 {
        return Some(format!(
            "line packs {statements} semicolon-separated Python statements onto one line"
        ));
    }
    None
}

fn strip_strings_and_hash_comment(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        match (escaped, quote, ch) {
            (true, _, _) => escaped = false,
            (false, Some(_), '\\') => escaped = true,
            (false, Some(q), c) if q == c => quote = None,
            (false, None, '#') => break,
            (false, None, c @ ('"' | '\'')) => quote = Some(c),
            (false, Some(_), _) => {}
            (false, None, c) => out.push(c),
        }
    }
    out
}

fn detect_python_silent_swallow(lines: &[&str], index: usize) -> Option<String> {
    if !is_broad_python_except(lines[index].trim()) {
        return None;
    }
    let body = collect_indented_body(lines, index)?;
    if body.len() == 1
        && matches!(
            body[0],
            "pass"
                | "..."
                | "return None"
                | "return True"
                | "return False"
                | "return []"
                | "return {}"
        )
    {
        return Some(format!(
            "broad exception handler silently swallows errors with `{}`",
            body[0]
        ));
    }
    None
}

fn is_broad_python_except(trimmed: &str) -> bool {
    trimmed == "except:"
        || trimmed == "except Exception:"
        || trimmed.starts_with("except Exception as ")
}

fn collect_indented_body<'a>(lines: &[&'a str], header_index: usize) -> Option<Vec<&'a str>> {
    let base_indent = super::leading_spaces(lines[header_index]);
    let mut statements = Vec::new();
    for line in &lines[header_index + 1..] {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if super::leading_spaces(line) <= base_indent {
            break;
        }
        if let Some(stmt) = parse_python_except_line(trimmed)? {
            statements.push(stmt);
        }
    }
    Some(statements)
}

fn parse_python_except_line(trimmed: &str) -> Option<Option<&str>> {
    if trimmed.starts_with('#') {
        return (!is_substantive_comment(trimmed)).then_some(None);
    }
    let Some((code, comment)) = trimmed.split_once('#') else {
        return Some(Some(trimmed));
    };
    if is_substantive_comment(comment) {
        return None;
    }
    let code_trimmed = code.trim();
    Some((!code_trimmed.is_empty()).then_some(code_trimmed))
}
