use std::collections::BTreeSet;
use std::path::Path;

use crate::detectors::concepts::{is_useful_concept_word, normalize_word, split_identifier_words};
use crate::model::RelatedLocation;

use super::super::{Occurrence, TypeShape};

pub(in crate::detectors::drift) fn field_overlap(
    left: &BTreeSet<String>,
    right: &BTreeSet<String>,
) -> f64 {
    let common = left.intersection(right).count();
    if common < 3 {
        return 0.0;
    }
    common as f64 / left.len().max(right.len()) as f64
}

pub(in crate::detectors::drift) fn shared_fields(group: &[&TypeShape]) -> Vec<String> {
    let Some((first, rest)) = group.split_first() else {
        return Vec::new();
    };
    let mut fields = first.fields.clone();
    for shape in rest {
        fields.retain(|field| shape.fields.contains(field));
    }
    fields.into_iter().collect()
}

pub(in crate::detectors::drift) fn concept_key(
    words: &[String],
    stop_words: &[&str],
    max_words: usize,
) -> String {
    let mut concepts = Vec::new();
    for word in words {
        let normalized = normalize_word(word);
        if !is_useful_concept_word(&normalized) || stop_words.contains(&normalized.as_str()) {
            continue;
        }
        if !concepts.contains(&normalized) {
            concepts.push(normalized);
        }
        if concepts.len() == max_words {
            break;
        }
    }

    concepts.join(" ")
}

pub(in crate::detectors::drift) fn path_words(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|component| component.as_os_str().to_str())
        .flat_map(path_component_words_from_str)
        .collect()
}

pub(in crate::detectors::drift) fn path_component_words(path: &Path) -> Vec<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(path_component_words_from_str)
        .unwrap_or_default()
}

pub(in crate::detectors::drift) fn path_component_words_from_str(component: &str) -> Vec<String> {
    let without_extension = component
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(component);
    split_identifier_words(without_extension)
}

pub(in crate::detectors::drift) fn normalize_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

pub(in crate::detectors::drift) fn strip_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let looks_rust = line_looks_like_rust_syntax(line);
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        // Double-slash line comment outside quotes.
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            return &line[..i];
        }
        // Skip inline block comment `/* ... */` so `#` or `//` inside it doesn't confuse scanning.
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment_inline(bytes, i + 2);
            continue;
        }
        // Rust raw string literal `r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`.
        if let Some(next_i) = skip_raw_string_inline(bytes, i) {
            i = next_i;
            continue;
        }
        // Double-quoted or backtick string literal.
        if matches!(b, b'"' | b'`') {
            i = skip_quoted_inline(bytes, i, b);
            continue;
        }
        // Single-quoted char or string literal (skip Rust lifetimes like `'a`, `'static`).
        if b == b'\'' {
            if let Some(next_i) = skip_char_literal_inline(bytes, i) {
                i = next_i;
                continue;
            }
            if !looks_rust && !is_rust_lifetime_context(bytes, i) {
                i = skip_quoted_inline(bytes, i, b'\'');
                continue;
            }
            i += 1;
            continue;
        }
        // `#` starts a line comment unless it is a Rust attribute (`#[` / `#![`) or C/C# directive.
        if b == b'#' && !is_non_comment_hash(bytes, i) {
            return &line[..i];
        }
        i += 1;
    }

    line
}

pub(in crate::detectors::drift) fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

pub(in crate::detectors::drift) fn leading_spaces(line: &str) -> usize {
    line.chars()
        .take_while(|character| character.is_ascii_whitespace())
        .count()
}

pub(in crate::detectors::drift) fn brace_delta(line: &str) -> isize {
    let active = strip_line_comment(line);
    let bytes = active.as_bytes();
    let looks_rust = line_looks_like_rust_syntax(active);
    let mut delta = 0isize;
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment_inline(bytes, i + 2);
            continue;
        }
        if let Some(next_i) = skip_raw_string_inline(bytes, i) {
            i = next_i;
            continue;
        }
        if matches!(b, b'"' | b'`') {
            i = skip_quoted_inline(bytes, i, b);
            continue;
        }
        if b == b'\'' {
            if let Some(next_i) = skip_char_literal_inline(bytes, i) {
                i = next_i;
                continue;
            }
            if !looks_rust && !is_rust_lifetime_context(bytes, i) {
                i = skip_quoted_inline(bytes, i, b'\'');
                continue;
            }
            i += 1;
            continue;
        }
        match b {
            b'{' => delta += 1,
            b'}' => delta -= 1,
            _ => {}
        }
        i += 1;
    }
    delta
}

fn line_looks_like_rust_syntax(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("fn ")
        || trimmed.starts_with("pub ")
        || trimmed.starts_with("pub(")
        || trimmed.starts_with("struct ")
        || trimmed.starts_with("enum ")
        || trimmed.starts_with("trait ")
        || trimmed.starts_with("impl ")
        || trimmed.starts_with("impl<")
        || trimmed.starts_with("#[")
        || trimmed.starts_with("#![")
        || trimmed.contains("&'")
        || trimmed.contains("<'")
}

fn is_non_comment_hash(bytes: &[u8], hash_idx: usize) -> bool {
    let next = bytes.get(hash_idx + 1).copied();
    if next == Some(b'[') || (next == Some(b'!') && bytes.get(hash_idx + 2) == Some(&b'[')) {
        return true;
    }
    // C/C++/C# preprocessor directives at start of line (`#include`, `#define`, `#pragma`, `#region`).
    let leading_only = bytes[..hash_idx].iter().all(|b| b.is_ascii_whitespace());
    if leading_only {
        let rest = std::str::from_utf8(&bytes[hash_idx + 1..])
            .unwrap_or("")
            .trim_start();
        return [
            "include",
            "define",
            "ifdef",
            "ifndef",
            "endif",
            "pragma",
            "region",
            "endregion",
        ]
        .iter()
        .any(|kw| {
            rest.strip_prefix(kw)
                .is_some_and(|tail| tail.is_empty() || !tail.as_bytes()[0].is_ascii_alphanumeric())
        });
    }
    false
}

fn is_rust_lifetime_context(bytes: &[u8], tick_idx: usize) -> bool {
    let next = bytes.get(tick_idx + 1).copied();
    if !next.is_some_and(|b| b.is_ascii_alphabetic() || b == b'_') {
        return false;
    }
    if tick_idx > 0 && matches!(bytes[tick_idx - 1], b'&' | b'<' | b':' | b'+') {
        return true;
    }
    // Check if there is no matching closing `'` on the same line.
    !bytes[tick_idx + 1..].contains(&b'\'')
}

fn skip_block_comment_inline(bytes: &[u8], mut i: usize) -> usize {
    while i + 1 < bytes.len() {
        if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            return i + 2;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_raw_string_inline(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    if matches!(bytes.get(i), Some(b'b' | b'c')) {
        i += 1;
    }
    if bytes.get(i) != Some(&b'r') {
        return None;
    }
    if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        return None;
    }
    i += 1;
    let mut hashes = 0usize;
    while bytes.get(i) == Some(&b'#') {
        hashes += 1;
        i += 1;
    }
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'"' && (0..hashes).all(|offset| bytes.get(i + 1 + offset) == Some(&b'#')) {
            return Some(i + 1 + hashes);
        }
        i += 1;
    }
    Some(bytes.len())
}

fn skip_quoted_inline(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_char_literal_inline(bytes: &[u8], start: usize) -> Option<usize> {
    if start + 2 >= bytes.len() {
        return None;
    }
    if bytes[start + 1] == b'\\' {
        let mut i = start + 2;
        while i < bytes.len() && i <= start + 12 {
            if bytes[i] == b'\'' {
                return Some(i + 1);
            }
            i += 1;
        }
        return None;
    }
    let rest = std::str::from_utf8(&bytes[start + 1..]).ok()?;
    let ch = rest.chars().next()?;
    let after = start + 1 + ch.len_utf8();
    (bytes.get(after) == Some(&b'\'')).then_some(after + 1)
}

pub(in crate::detectors::drift) fn related_location(occurrence: &Occurrence) -> RelatedLocation {
    RelatedLocation {
        entity_key: None,
        ..occurrence.clone()
    }
}
