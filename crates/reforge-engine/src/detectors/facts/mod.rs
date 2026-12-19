use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::detectors::similarity::{ParsedSourceFile, SourceFile};
use crate::scan::is_test_source;
use crate::scan::paths::relative_path;

pub(crate) mod boundaries;
pub(crate) mod gaming;
pub(crate) mod resources;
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
        Self {
            path,
            source,
            lines: source.source.lines().collect(),
        }
    }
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
    let mut in_triple_quote = false;
    for line in &ctx.lines {
        if advance_triple_quote_line(line.trim(), &mut in_triple_quote) {
            continue;
        }
        let code = strip_code_line_literals_and_comments_for_family(line, family);
        tokenize_identifiers(&code, counts);
    }
}

pub(crate) fn advance_triple_quote_line(trimmed: &str, in_triple_quote: &mut bool) -> bool {
    let triple_count = trimmed.matches("\"\"\"").count() + trimmed.matches("'''").count();
    if triple_count % 2 == 1 {
        *in_triple_quote = !*in_triple_quote;
        return true;
    }
    *in_triple_quote || triple_count > 0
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
    family: Option<crate::lang::LanguageFamily>,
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

fn has_hash_comments(family: Option<crate::lang::LanguageFamily>) -> bool {
    use crate::lang::LanguageFamily;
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
    family: Option<crate::lang::LanguageFamily>,
    chars: &[char],
    index: usize,
) -> bool {
    ch == '\''
        && family == Some(crate::lang::LanguageFamily::Rust)
        && rust_lifetime_at(chars, index)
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
    let ident_hits = counts.get(ident).copied().unwrap_or(0);
    let camel_hits = if camel != *ident {
        counts.get(&camel).copied().unwrap_or(0)
    } else {
        0
    };
    ident_hits == 0 && camel_hits == 0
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
mod tests {
    use super::*;
    use crate::lang::LanguageFamily;

    #[test]
    fn rust_lifetimes_and_utf8_survive_code_stripping() {
        let code = strip_code_line_literals_and_comments_for_family(
            "fn call<'a>(payload: &'a Payload) -> &'a str { let label = \"中文\"; label }",
            Some(LanguageFamily::Rust),
        );
        assert!(code.contains("call"));
        assert!(code.contains("payload"));
        assert!(code.contains("label"));
        assert!(!code.contains("中文"));
    }

    #[test]
    fn python_hash_comments_and_quotes_are_stripped() {
        let code = strip_code_line_literals_and_comments_for_family(
            "value = 'payload.name'  # apply(payload)",
            Some(LanguageFamily::Python),
        );
        assert!(!code.contains("payload"));
        assert!(!code.contains("apply"));
    }
}
