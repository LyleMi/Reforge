use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::detectors::similarity::{ParsedSourceFile, SourceFile};
use crate::lang::LanguageFamily;
use crate::scan::is_test_source;
use crate::scan::paths::relative_path;

pub(crate) mod boundaries;
pub(crate) mod gaming;
pub(crate) mod resources;
mod resources_sql;
pub(crate) mod vocabulary;

pub(crate) use boundaries::{BoundaryEntry, BoundarySchema, CliFlagDecl, HttpMethod};
pub(crate) use gaming::GamingFinding;
pub(crate) use resources::{AccessMode, ResourceAccess, ResourceKind};
pub(crate) use vocabulary::{NamedConstant, VocabularySet};

pub(crate) struct FileContext<'a> {
    pub(crate) path: &'a str,
    pub(crate) source: &'a SourceFile,
    pub(crate) lines: Vec<&'a str>,
}

impl<'a> FileContext<'a> {
    fn new(path: &'a str, source: &'a SourceFile) -> Self {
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
    let mut cursor = cfg_idx + 1;
    while cursor < lines.len() {
        let trimmed = lines[cursor].trim();
        if trimmed.is_empty() || trimmed.starts_with("#[") || trimmed.starts_with("//") {
            cursor += 1;
            continue;
        }
        if !trimmed.starts_with("mod ") && !trimmed.starts_with("pub mod ") {
            return None;
        }
        if !trimmed.contains('{') {
            return None;
        }
        let mut depth: isize = 0;
        for (offset, line) in lines[cursor..].iter().enumerate() {
            for ch in line.chars() {
                match ch {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ => {}
                }
            }
            if depth <= 0 {
                return Some((cursor, cursor + offset));
            }
        }
        return Some((cursor, lines.len() - 1));
    }
    None
}

#[derive(Debug, Default)]
pub(crate) struct WorkspaceFacts {
    pub(crate) vocabularies: Vec<VocabularySet>,
    pub(crate) constants: Vec<NamedConstant>,
    pub(crate) resources: Vec<ResourceAccess>,
    pub(crate) boundaries: Vec<BoundaryEntry>,
    pub(crate) cli_flags: Vec<CliFlagDecl>,
    pub(crate) schemas: Vec<BoundarySchema>,
    pub(crate) gaming: Vec<GamingFinding>,
    /// Code-only identifier counts (string literals and comments stripped).
    pub(crate) identifier_counts: BTreeMap<String, usize>,
}

pub(crate) fn extract_workspace_facts(
    root: &Path,
    parsed_sources: &[ParsedSourceFile],
    sources: &[SourceFile],
) -> WorkspaceFacts {
    let mut facts = WorkspaceFacts::default();

    for source in sources {
        if is_test_source(&source.path) {
            continue;
        }
        let rel = relative_path(root, &source.display_path);
        let ctx = FileContext::new(&rel, source);
        collect_code_identifiers(&ctx, &mut facts.identifier_counts);
        resources::extract_file_resources(&ctx, &mut facts.resources);
        boundaries::extract_file_boundaries(
            &ctx,
            &mut facts.boundaries,
            &mut facts.cli_flags,
            &mut facts.schemas,
        );
        gaming::extract_file_gaming(&ctx, &mut facts.gaming);
        vocabulary::extract_file_constants(&ctx, &mut facts.constants);
    }

    let parsed_paths = parsed_sources
        .iter()
        .map(|parsed| relative_path(root, &parsed.file.display_path))
        .collect::<BTreeSet<_>>();

    for parsed in parsed_sources {
        if is_test_source(&parsed.file.path) {
            continue;
        }
        let rel = relative_path(root, &parsed.file.display_path);
        vocabulary::extract_parsed_vocabularies(&rel, parsed, &mut facts.vocabularies);
    }

    for source in sources {
        let rel = relative_path(root, &source.display_path);
        if is_test_source(&source.path) || parsed_paths.contains(rel.as_str()) {
            continue;
        }
        let ctx = FileContext::new(&rel, source);
        vocabulary::extract_text_vocabularies(&ctx, &mut facts.vocabularies);
    }

    boundaries::enrich_boundary_effects(&mut facts.boundaries, &facts.resources);
    gaming::extract_trivial_wrappers(
        root,
        parsed_sources,
        &facts.identifier_counts,
        &mut facts.gaming,
    );

    facts
}

fn collect_code_identifiers(ctx: &FileContext<'_>, counts: &mut BTreeMap<String, usize>) {
    let family = crate::lang::adapter_for_path(&ctx.source.path).map(|adapter| adapter.family);
    let mut in_triple_quote: Option<char> = None;
    for line in &ctx.lines {
        if advance_triple_quote_line(line.trim(), family, &mut in_triple_quote) {
            continue;
        }
        let code = strip_code_line_literals_and_comments_for_family(line, family);
        tokenize_identifiers(&code, counts);
    }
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

fn advance_regular_quote(chars: &[char], i: usize, active: char, quote: &mut Option<char>) -> usize {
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
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        if let Some(active) = quote {
            i += consume_quoted_chars(&chars, i, active, &mut quote, &mut out);
            continue;
        }
        if is_line_comment_start(&chars, i, hash_comments) {
            break;
        }
        if is_quote_char(chars[i]) && !is_rust_lifetime_marker(chars[i], family, &chars, i) {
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

fn tokenize_identifiers(code: &str, counts: &mut BTreeMap<String, usize>) {
    let mut token = String::new();
    for ch in code.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            token.push(ch);
        } else if !token.is_empty() {
            record_identifier(&token, counts);
            token.clear();
        }
    }
    if !token.is_empty() {
        record_identifier(&token, counts);
    }
}

fn record_identifier(token: &str, counts: &mut BTreeMap<String, usize>) {
    if token.len() < 2 || token.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        return;
    }
    *counts.entry(token.to_string()).or_insert(0) += 1;
}

pub(crate) fn is_cli_flag_unused(flag: &CliFlagDecl, counts: &BTreeMap<String, usize>) -> bool {
    let ident = &flag.canonical_ident;
    let camel = to_camel_case(ident);
    let pascal = to_pascal_case(ident);
    let mut total_hits = counts.get(ident).copied().unwrap_or(0);
    if camel != *ident {
        total_hits += counts.get(&camel).copied().unwrap_or(0);
    }
    if pascal != *ident && pascal != camel {
        total_hits += counts.get(&pascal).copied().unwrap_or(0);
    }
    total_hits <= flag.declaration_hits
}

fn to_camel_case(snake: &str) -> String {
    let mut out = String::with_capacity(snake.len());
    let mut upper_next = false;
    for ch in snake.chars() {
        if ch == '_' {
            upper_next = true;
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

fn to_pascal_case(snake: &str) -> String {
    let mut out = String::with_capacity(snake.len());
    let mut upper_next = true;
    for ch in snake.chars() {
        if ch == '_' {
            upper_next = true;
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn module_bucket(display_path: &str) -> String {
    let normalized = display_path.replace('\\', "/");
    let parts = normalized
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    match parts.len() {
        0 => ".".to_string(),
        1 | 2 => parts[0].to_string(),
        _ => format!("{}/{}", parts[0], parts[1]),
    }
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

#[cfg(test)]
mod tests;
