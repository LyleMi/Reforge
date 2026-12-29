//! Byte-blanking and Tree-sitter AST string/character literal decoding helpers.

use std::ops::Range;

use tree_sitter::Node;

use super::node_kinds::{is_char_literal_kind, is_static_string_node_kind, is_string_literal_kind};

/// Blank all non-newline bytes within `range` with ASCII spaces while preserving
/// byte offsets and `\n` / `\r` line endings.
pub(crate) fn blank_non_newlines(bytes: &mut [u8], range: Range<usize>) {
    let start = range.start.min(bytes.len());
    let end = range.end.min(bytes.len());
    if start >= end {
        return;
    }
    for byte in &mut bytes[start..end] {
        if !matches!(*byte, b'\n' | b'\r') {
            *byte = b' ';
        }
    }
}

/// Replace all UTF-8-aligned byte ranges in `source` with ASCII spaces while preserving
/// line endings (1:1 line and byte-offset alignment).
pub(crate) fn blank_byte_ranges(source: &str, ranges: &[Range<usize>]) -> String {
    if ranges.is_empty() {
        return source.to_string();
    }
    let mut bytes = source.as_bytes().to_vec();
    for range in ranges {
        if range.start >= range.end
            || range.end > source.len()
            || !source.is_char_boundary(range.start)
            || !source.is_char_boundary(range.end)
        {
            continue;
        }
        blank_non_newlines(&mut bytes, range.clone());
    }
    String::from_utf8(bytes).unwrap_or_else(|_| source.to_string())
}

/// Decode the inner text of a Tree-sitter string literal node without any
/// hand-rolled delimiter scanning loops.
pub(crate) fn decode_ast_string_literal(node: Node<'_>, source: &str) -> Option<String> {
    let kind = node.kind();
    if kind == "bare_string" {
        let text = node.utf8_text(source.as_bytes()).ok()?.trim();
        return (!text.is_empty()).then(|| text.to_string());
    }
    if !is_string_literal_kind(kind) {
        return None;
    }
    let raw = node.utf8_text(source.as_bytes()).ok()?.trim();
    decode_quoted_literal_text(kind, raw, false)
}

/// Decode the inner text of a Tree-sitter static string or character/rune
/// literal node, unescaping common single- and double-quoted escape sequences
/// while preserving raw string contents verbatim.
pub(crate) fn decode_ast_string_or_char_literal(node: Node<'_>, source: &str) -> Option<String> {
    let kind = node.kind();
    if !is_static_string_node_kind(kind) && !is_char_literal_kind(kind) {
        return None;
    }
    let raw = node.utf8_text(source.as_bytes()).ok()?.trim();
    decode_quoted_literal_text(kind, raw, true)
}

fn decode_quoted_literal_text(kind: &str, raw: &str, unescape_non_json: bool) -> Option<String> {
    if kind == "raw_string_literal" || kind == "verbatim_string_literal" {
        return decode_raw_string_text(raw);
    }
    let stripped = strip_string_prefix(raw);
    let prefix = &raw[..raw.len() - stripped.len()];
    let is_raw_prefix = prefix.bytes().any(|b| matches!(b, b'r' | b'R'));
    let bytes = stripped.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let first = bytes[0];
    let last = bytes[bytes.len() - 1];
    if first != last || !matches!(first, b'"' | b'\'' | b'`') {
        return None;
    }
    // Triple-quoted strings (Python/Java/Kotlin/C#).
    if bytes.len() >= 6
        && bytes[1] == first
        && bytes[2] == first
        && bytes[bytes.len() - 2] == first
        && bytes[bytes.len() - 3] == first
    {
        return Some(stripped[3..stripped.len() - 3].to_string());
    }
    let inner = &stripped[1..stripped.len() - 1];
    if first == b'"' && !is_raw_prefix {
        if let Ok(parsed) = serde_json::from_str::<String>(stripped) {
            return Some(parsed);
        }
        if unescape_non_json {
            return Some(unescape_basic_escapes(inner));
        }
    }
    if first == b'\'' && !is_raw_prefix && unescape_non_json {
        return Some(unescape_basic_escapes(inner));
    }
    Some(inner.to_string())
}

fn unescape_basic_escapes(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(escaped) = chars.next()
        {
            match escaped {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '0' => out.push('\0'),
                other => out.push(other),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn decode_raw_string_text(raw: &str) -> Option<String> {
    let stripped = strip_string_prefix(raw);
    let hashes = stripped.bytes().take_while(|&b| b == b'#').count();
    if stripped.len() < hashes * 2 + 2 || !stripped.bytes().rev().take(hashes).all(|b| b == b'#') {
        return None;
    }
    let inner = &stripped[hashes..stripped.len() - hashes];
    let bytes = inner.as_bytes();
    if bytes.len() < 2
        || bytes[0] != bytes[bytes.len() - 1]
        || !matches!(bytes[0], b'"' | b'\'' | b'`')
    {
        return None;
    }
    // C# raw string literals use 3+ matching double quotes (`"""..."""`).
    if hashes == 0 && bytes[0] == b'"' {
        let quotes = bytes
            .iter()
            .take_while(|&&b| b == b'"')
            .count()
            .min(bytes.len() / 2);
        if quotes >= 3 && bytes.iter().rev().take(quotes).all(|&b| b == b'"') {
            return Some(inner[quotes..inner.len() - quotes].to_string());
        }
    }
    Some(inner[1..inner.len() - 1].to_string())
}

fn strip_string_prefix(raw: &str) -> &str {
    raw.trim_start_matches(|ch: char| ch.is_ascii_alphabetic() || matches!(ch, '@' | '$'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blanks_byte_ranges_and_decodes_string_literals() {
        let source = "let a = 1; // 注释\nlet b = \"秘密\";\n";
        let comment_start = source.find("//").unwrap();
        let comment_end = source.find('\n').unwrap();
        let str_start = source.find('"').unwrap();
        let str_end = source.rfind('"').unwrap() + 1;
        let blanked = blank_byte_ranges(source, &[comment_start..comment_end, str_start..str_end]);
        assert_eq!(blanked.lines().count(), 2);
        assert!(blanked.starts_with("let a = 1; "));
        assert!(blanked.contains("\nlet b = "));
        assert!(!blanked.contains("注释"));
        assert!(!blanked.contains("秘密"));

        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let rs = r##"const A: &str = "hello\nworld"; const B: &str = r#"raw "text""#;"##;
        let tree = parser.parse(rs, None).unwrap();
        let mut decoded = Vec::new();
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            if let Some(text) = decode_ast_string_literal(node, rs) {
                decoded.push(text);
                continue;
            }
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                stack.push(child);
            }
        }
        decoded.sort();
        assert_eq!(decoded, vec!["hello\nworld", "raw \"text\""]);

        let mut py_parser = tree_sitter::Parser::new();
        py_parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .unwrap();
        let py = "x = r\"foo\\nbar\"\n";
        let py_tree = py_parser.parse(py, None).unwrap();
        let mut py_decoded = Vec::new();
        let mut py_stack = vec![py_tree.root_node()];
        while let Some(node) = py_stack.pop() {
            if let Some(text) = decode_ast_string_literal(node, py) {
                py_decoded.push(text);
                continue;
            }
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                py_stack.push(child);
            }
        }
        assert_eq!(py_decoded, vec!["foo\\nbar"]);
        assert_eq!(
            decode_raw_string_text("\"\"\"raw\"\"\""),
            Some("raw".into())
        );
        assert_eq!(decode_raw_string_text("\"\"\"\"\"\""), Some(String::new()));
        assert_eq!(
            decode_quoted_literal_text("char_literal", "b'\\''", true),
            Some("'".into())
        );
        assert_eq!(
            decode_quoted_literal_text("char_literal", "b'\\\\'", true),
            Some("\\".into())
        );
        assert_eq!(
            decode_quoted_literal_text("string_literal", "\"a\\0b\"", true),
            Some("a\0b".into())
        );
        assert_eq!(
            decode_quoted_literal_text("char_literal", "'\\0'", true),
            Some("\0".into())
        );
        assert_eq!(
            decode_quoted_literal_text("char_literal", "'\\'", true),
            Some("\\".into())
        );
        assert_eq!(
            decode_quoted_literal_text("string", "r'\\n'", true),
            Some("\\n".into())
        );
    }
}
