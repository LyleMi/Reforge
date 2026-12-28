use std::collections::BTreeSet;
use std::path::Path;

use crate::detectors::similarity::SourceFile;
use crate::lang::LanguageFamily;

pub(crate) const TENANT_SCOPE_COLUMNS: &[&str] = &[
    "org_id",
    "organization_id",
    "tenant_id",
    "account_id",
    "workspace_id",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ResourceKind {
    SqlTable,
    StateFile,
    EnvVar,
}

impl ResourceKind {
    pub(crate) const fn prefix(self) -> &'static str {
        match self {
            Self::SqlTable => "sql_table",
            Self::StateFile => "file",
            Self::EnvVar => "env",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum AccessMode {
    Read,
    Write,
}

#[derive(Debug, Clone)]
pub(crate) struct ResourceAccess {
    pub(crate) kind: ResourceKind,
    pub(crate) name: String,
    pub(crate) access: AccessMode,
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) filter_columns: BTreeSet<String>,
}

impl ResourceAccess {
    pub(crate) fn canonical_id(&self) -> String {
        format!("{}:{}", self.kind.prefix(), self.name)
    }
}

pub(crate) struct FileContext<'a> {
    pub(crate) path: &'a str,
    pub(crate) source: &'a SourceFile,
    pub(crate) lines: Vec<&'a str>,
}

impl<'a> FileContext<'a> {
    pub(super) fn new(path: &'a str, source: &'a SourceFile) -> Self {
        let lines = production_source_lines(&source.path, &source.source);
        Self {
            path,
            source,
            lines,
        }
    }
}

/// For Rust source files, exclude inline `#[cfg(test)] mod ... { ... }` regions
/// from line-based production fact extraction while keeping 1-based line indices
/// aligned by blanking test-module lines.
fn production_source_lines<'a>(path: &Path, source: &'a str) -> Vec<&'a str> {
    let mut lines: Vec<&'a str> = source.lines().collect();
    if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
        return lines;
    }
    let mut idx = 0;
    while idx < lines.len() {
        let trimmed = lines[idx].trim();
        if is_rust_cfg_test_line(trimmed)
            && let Some((mod_start, mod_end)) = find_inline_rust_mod_span(&lines, idx)
        {
            for line in &mut lines[idx..=mod_end] {
                *line = "";
            }
            idx = mod_end.max(mod_start) + 1;
            continue;
        }
        idx += 1;
    }
    lines
}

fn is_rust_cfg_test_line(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|ch| !ch.is_whitespace()).collect();
    compact == "#[cfg(test)]"
}

fn find_inline_rust_mod_span(lines: &[&str], cfg_idx: usize) -> Option<(usize, usize)> {
    super::rust_braces::find_inline_rust_mod_span(lines, cfg_idx)
}

#[derive(Clone, Copy)]
struct TripleQuoteRules {
    single_triple: bool,
    hash_comments: bool,
    backslash_escapes_in_triple: bool,
}

fn triple_quote_rules(family: Option<LanguageFamily>) -> Option<TripleQuoteRules> {
    match family {
        Some(LanguageFamily::Python) => Some(TripleQuoteRules {
            single_triple: true,
            hash_comments: true,
            backslash_escapes_in_triple: true,
        }),
        Some(LanguageFamily::Kotlin | LanguageFamily::Java | LanguageFamily::CSharp) => {
            Some(TripleQuoteRules {
                single_triple: false,
                hash_comments: false,
                backslash_escapes_in_triple: false,
            })
        }
        _ => None,
    }
}

pub(crate) fn advance_triple_quote_line(
    trimmed: &str,
    family: Option<LanguageFamily>,
    in_triple_quote: &mut Option<char>,
) -> bool {
    let Some(rules) = triple_quote_rules(family) else {
        return false;
    };
    let started_inside = in_triple_quote.is_some();
    if !started_inside && is_triple_quote_comment_line(trimmed, rules.hash_comments) {
        return false;
    }

    let saw_triple = scan_triple_quotes_on_line(trimmed, rules, in_triple_quote);
    if started_inside || in_triple_quote.is_some() {
        return true;
    }
    saw_triple
        && (trimmed.starts_with("\"\"\"") || (rules.single_triple && trimmed.starts_with("'''")))
}

fn is_triple_quote_comment_line(trimmed: &str, hash_comments: bool) -> bool {
    if hash_comments {
        trimmed.starts_with('#')
    } else {
        trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*')
    }
}

fn scan_triple_quotes_on_line(
    trimmed: &str,
    rules: TripleQuoteRules,
    in_triple_quote: &mut Option<char>,
) -> bool {
    let chars: Vec<char> = trimmed.chars().collect();
    let mut saw_triple = false;
    let mut quote: Option<char> = None;
    let mut i = 0;

    while i < chars.len() {
        if let Some(delim) = *in_triple_quote {
            if rules.backslash_escapes_in_triple && chars[i] == '\\' {
                i += 2;
            } else if has_triple_delim(&chars, i, delim) {
                *in_triple_quote = None;
                saw_triple = true;
                i += 3;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(active) = quote {
            i = advance_regular_quote(&chars, i, active, &mut quote);
            continue;
        }
        if is_line_comment_start(&chars, i, rules.hash_comments) {
            break;
        }
        if is_opening_triple_quote(&chars, i, rules.single_triple) {
            *in_triple_quote = Some(chars[i]);
            saw_triple = true;
            i += 3;
            continue;
        }
        if matches!(chars[i], '"' | '\'') {
            quote = Some(chars[i]);
        }
        i += 1;
    }
    saw_triple
}

fn has_triple_delim(chars: &[char], i: usize, delim: char) -> bool {
    i + 2 < chars.len() && chars[i] == delim && chars[i + 1] == delim && chars[i + 2] == delim
}

fn is_opening_triple_quote(chars: &[char], i: usize, single_triple: bool) -> bool {
    has_triple_delim(chars, i, '"') || (single_triple && has_triple_delim(chars, i, '\''))
}

fn advance_regular_quote(
    chars: &[char],
    i: usize,
    active: char,
    quote: &mut Option<char>,
) -> usize {
    if chars[i] == '\\' {
        return i + 2;
    }
    if chars[i] == active {
        *quote = None;
    }
    i + 1
}

pub(crate) fn is_outside_quotes(line: &str, byte_pos: usize) -> bool {
    let mut quote: Option<u8> = None;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < byte_pos && i < bytes.len() {
        let byte = bytes[i];
        match quote {
            Some(_) if byte == b'\\' => i += 1,
            Some(q) if byte == q => quote = None,
            None if matches!(byte, b'"' | b'\'' | b'`') => quote = Some(byte),
            _ => {}
        }
        i += 1;
    }
    quote.is_none()
}

pub(crate) fn strip_trailing_comment_outside_quotes(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        match quote {
            Some(_) if byte == b'\\' => i += 2,
            Some(q) => {
                if byte == q {
                    quote = None;
                }
                i += 1;
            }
            None if byte == b'#' || (byte == b'/' && bytes.get(i + 1) == Some(&b'/')) => {
                return &text[..i];
            }
            None => {
                if matches!(byte, b'"' | b'\'') {
                    quote = Some(byte);
                }
                i += 1;
            }
        }
    }
    text
}

pub(crate) fn is_upper_snake_ident(
    name: &str,
    min_len: usize,
    max_len: usize,
    require_underscore: bool,
) -> bool {
    (min_len..=max_len).contains(&name.len())
        && (!require_underscore || name.contains('_'))
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && name.bytes().any(|b| b.is_ascii_uppercase())
}

pub(crate) fn strip_code_line_literals_and_comments(line: &str) -> String {
    strip_code_line_literals_and_comments_for_family(line, None)
}

pub(crate) fn strip_code_line_literals_and_comments_for_family(
    line: &str,
    family: Option<LanguageFamily>,
) -> String {
    let chars = line.chars().collect::<Vec<_>>();
    let hash_comments = has_hash_comments(family);
    let dash_comments = family == Some(LanguageFamily::Lean);
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        if let Some(active) = quote {
            i += consume_quoted_chars(&chars, i, active, &mut quote, &mut out);
            continue;
        }
        if is_line_comment_start(&chars, i, hash_comments)
            || (dash_comments && chars[i] == '-' && chars.get(i + 1) == Some(&'-'))
        {
            break;
        }
        if is_quote_char(chars[i])
            && !is_rust_lifetime_marker(chars[i], family, &chars, i)
            && !is_lean_non_quote(chars[i], family, &chars, i)
        {
            quote = Some(chars[i]);
            out.push(' ');
        } else {
            out.push(chars[i]);
        }
        i += 1;
    }
    out
}

fn has_hash_comments(family: Option<LanguageFamily>) -> bool {
    matches!(
        family,
        None | Some(
            LanguageFamily::Python
                | LanguageFamily::Ruby
                | LanguageFamily::Bash
                | LanguageFamily::PowerShell
                | LanguageFamily::Php
        )
    )
}

fn consume_quoted_chars(
    chars: &[char],
    start: usize,
    active: char,
    quote: &mut Option<char>,
    out: &mut String,
) -> usize {
    let ch = chars[start];
    out.push(' ');
    if ch == '\\' {
        if start + 1 < chars.len() {
            out.push(' ');
            return 2;
        }
        return 1;
    }
    if ch == active {
        *quote = None;
    }
    1
}

fn is_line_comment_start(chars: &[char], index: usize, hash_comments: bool) -> bool {
    chars[index] == '#' && hash_comments
        || chars[index] == '/' && chars.get(index + 1) == Some(&'/')
}

fn is_quote_char(ch: char) -> bool {
    matches!(ch, '"' | '\'' | '`')
}

fn is_rust_lifetime_marker(
    ch: char,
    family: Option<LanguageFamily>,
    chars: &[char],
    index: usize,
) -> bool {
    ch == '\'' && family == Some(LanguageFamily::Rust) && rust_lifetime_at(chars, index)
}

fn is_lean_non_quote(
    ch: char,
    family: Option<LanguageFamily>,
    chars: &[char],
    index: usize,
) -> bool {
    if family != Some(LanguageFamily::Lean) {
        return false;
    }
    if ch == '`' {
        return true;
    }
    if ch != '\'' {
        return false;
    }
    let preceded_by_ident =
        index > 0 && (chars[index - 1].is_alphanumeric() || matches!(chars[index - 1], '_' | '\''));
    if preceded_by_ident {
        return true;
    }
    let mut probe = index + 1;
    if chars.get(probe) == Some(&'\\') {
        probe += 1;
    }
    !(chars.get(probe).is_some_and(|&c| c != '\'') && chars.get(probe + 1) == Some(&'\''))
}

fn rust_lifetime_at(chars: &[char], index: usize) -> bool {
    let mut probe = index + 1;
    if chars.get(probe) == Some(&'\\') {
        probe += 1;
    }
    if chars.get(probe).is_none_or(|ch| ch.is_whitespace()) {
        return false;
    }
    probe += 1;
    chars.get(probe) != Some(&'\'')
}

pub(crate) fn leading_spaces(line: &str) -> usize {
    line.bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count()
}

pub(crate) fn contains_bounded_token(
    haystack: &str,
    needle: &str,
    reject_dot_before: bool,
) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    haystack.match_indices(needle).any(|(idx, _)| {
        let before_ok = idx == 0 || {
            let before = bytes[idx - 1];
            !(before.is_ascii_alphanumeric()
                || before == b'_'
                || (reject_dot_before && before == b'.'))
        };
        let after_idx = idx + needle.len();
        let after_ok = after_idx >= bytes.len() || {
            let after = bytes[after_idx];
            !(after.is_ascii_alphanumeric() || after == b'_')
        };
        before_ok && after_ok
    })
}

pub(crate) fn first_quoted_literal(text: &str) -> Option<String> {
    first_quoted_literal_with_end(text).map(|(literal, _)| literal)
}

pub(super) fn first_quoted_literal_with_end(text: &str) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let start = bytes.iter().position(|b| matches!(b, b'"' | b'\''))?;
    read_quoted_span(text, bytes, start, bytes[start])
}

pub(crate) fn quoted_literals(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            i += 1;
            continue;
        }
        if let Some((literal, next_idx)) = read_quoted_span(text, bytes, i, quote) {
            out.push(literal);
            i = next_idx;
        } else {
            break;
        }
    }
    out
}

pub(crate) fn read_quoted_span(
    text: &str,
    bytes: &[u8],
    start_quote: usize,
    quote: u8,
) -> Option<(String, usize)> {
    let mut cursor = start_quote + 1;
    while cursor < bytes.len() {
        if bytes[cursor] == b'\\' {
            cursor += 2;
            continue;
        }
        if bytes[cursor] == quote {
            return Some((text[start_quote + 1..cursor].to_string(), cursor + 1));
        }
        cursor += 1;
    }
    None
}
