//! Byte-blanking and Tree-sitter AST string/character literal decoding helpers.

use std::ops::Range;

use tree_sitter::Node;

use super::node_kinds::{is_char_literal_kind, is_static_string_node_kind, is_string_literal_kind};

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
        for byte in &mut bytes[range.start..range.end] {
            if !matches!(*byte, b'\n' | b'\r') {
                *byte = b' ';
            }
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| source.to_string())
}

pub(crate) fn decode_ast_string_literal(node: Node<'_>, source: &str) -> Option<String> {
    let kind = node.kind();
    if !is_string_literal_kind(kind) {
        return None;
    }
    decode_quoted_literal_text(kind, node.utf8_text(source.as_bytes()).ok()?.trim())
}

pub(crate) fn decode_ast_string_or_char_literal(node: Node<'_>, source: &str) -> Option<String> {
    let kind = node.kind();
    if !is_static_string_node_kind(kind) && !is_char_literal_kind(kind) {
        return None;
    }
    decode_quoted_literal_text(kind, node.utf8_text(source.as_bytes()).ok()?.trim())
}

fn decode_quoted_literal_text(kind: &str, raw: &str) -> Option<String> {
    let stripped = strip_string_prefix(raw);
    let prefix = &raw[..raw.len() - stripped.len()];
    if prefix.contains('@') || kind == "verbatim_string_literal" {
        return stripped
            .strip_prefix('"')?
            .strip_suffix('"')
            .map(|inner| inner.replace("\"\"", "\""));
    }
    if kind == "raw_string_literal" {
        return decode_raw_string_text(raw);
    }
    let is_raw = prefix.bytes().any(|b| matches!(b, b'r' | b'R'));
    let bytes = stripped.as_bytes();
    if bytes.len() < 2
        || bytes[0] != bytes[bytes.len() - 1]
        || !matches!(bytes[0], b'"' | b'\'' | b'`')
    {
        return None;
    }
    let (inner, raw_mode) = if bytes[0] == b'"'
        && let Some(multi) = strip_multi_double_quotes(stripped)
    {
        (multi, is_raw || kind == "interpolated_string_expression")
    } else if bytes[0] != b'"'
        && bytes.len() >= 6
        && bytes[1..3] == [bytes[0], bytes[0]]
        && bytes[bytes.len() - 3..bytes.len() - 1] == [bytes[0], bytes[0]]
    {
        (&stripped[3..stripped.len() - 3], is_raw)
    } else {
        (&stripped[1..stripped.len() - 1], is_raw)
    };
    Some(if raw_mode {
        inner.to_string()
    } else {
        unescape_string_escapes(inner)
    })
}

fn unescape_string_escapes(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let Some(esc) = chars.next() else {
            out.push('\\');
            break;
        };
        match esc {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            '0' => out.push('\0'),
            'b' => out.push('\x08'),
            'f' => out.push('\x0c'),
            '\\' | '"' | '\'' | '`' | '/' => out.push(esc),
            'x' => {
                if let Some(c) = take_hex(&mut chars, 2).and_then(char::from_u32) {
                    out.push(c);
                } else {
                    out.push_str("\\x");
                }
            }
            'u' => decode_unicode_escape(&mut chars, &mut out),
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}

fn take_hex(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, count: usize) -> Option<u32> {
    let mut probe = chars.clone();
    let mut value = 0u32;
    for _ in 0..count {
        value = (value << 4) | probe.next()?.to_digit(16)?;
    }
    *chars = probe;
    Some(value)
}

fn decode_unicode_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, out: &mut String) {
    if chars.peek() == Some(&'{') {
        let mut probe = chars.clone();
        probe.next();
        let (mut value, mut digits) = (0u32, 0usize);
        for ch in probe.by_ref() {
            if ch == '}' {
                if digits > 0
                    && let Some(c) = char::from_u32(value)
                {
                    *chars = probe;
                    out.push(c);
                    return;
                }
                break;
            }
            let Some(d) = ch.to_digit(16) else { break };
            digits += 1;
            if digits > 6 {
                break;
            }
            value = (value << 4) | d;
        }
        out.push_str("\\u");
        return;
    }
    if let Some(first) = take_hex(chars, 4) {
        if (0xD800..=0xDBFF).contains(&first) {
            let mut probe = chars.clone();
            if probe.next() == Some('\\')
                && probe.next() == Some('u')
                && let Some(second) = take_hex(&mut probe, 4)
                && (0xDC00..=0xDFFF).contains(&second)
                && let Some(c) =
                    char::from_u32(0x10000 + (((first - 0xD800) << 10) | (second - 0xDC00)))
            {
                *chars = probe;
                out.push(c);
                return;
            }
        }
        if let Some(c) = char::from_u32(first) {
            out.push(c);
            return;
        }
    }
    out.push_str("\\u");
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
    if hashes == 0
        && bytes[0] == b'"'
        && let Some(multi) = strip_multi_double_quotes(inner)
    {
        return Some(multi.to_string());
    }
    Some(inner[1..inner.len() - 1].to_string())
}

fn strip_multi_double_quotes(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    let q = b
        .iter()
        .take_while(|&&c| c == b'"')
        .count()
        .min(b.iter().rev().take_while(|&&c| c == b'"').count())
        .min(b.len() / 2);
    (q >= 3).then(|| &s[q..s.len() - q])
}

fn strip_string_prefix(raw: &str) -> &str {
    raw.trim_start_matches(|ch: char| ch.is_ascii_alphabetic() || matches!(ch, '@' | '$'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_all(language: tree_sitter::Language, source: &str) -> Vec<String> {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).unwrap();
        let tree = parser.parse(source, None).unwrap();
        let (mut out, mut stack) = (Vec::new(), vec![tree.root_node()]);
        while let Some(node) = stack.pop() {
            if let Some(text) = decode_ast_string_literal(node, source) {
                out.push(text);
                continue;
            }
            let children: Vec<_> = node.named_children(&mut node.walk()).collect();
            stack.extend(children.into_iter().rev());
        }
        out
    }

    #[test]
    fn blanks_byte_ranges_and_decodes_literals_across_languages() {
        let source = "let a = 1; // 注释\nlet b = \"秘密\";\n";
        let blanked = blank_byte_ranges(
            source,
            &[
                source.find("//").unwrap()..source.find('\n').unwrap(),
                source.find('"').unwrap()..source.rfind('"').unwrap() + 1,
            ],
        );
        assert_eq!(blanked.lines().count(), 2);
        assert!(!blanked.contains("注释") && !blanked.contains("秘密"));
        assert_eq!(
            decode_raw_string_text("\"\"\"raw\"\"\"").as_deref(),
            Some("raw")
        );
        assert_eq!(
            decode_quoted_literal_text("char_literal", "b'\\''").as_deref(),
            Some("'")
        );
        assert_eq!(
            decode_quoted_literal_text("string", "r'\\n'").as_deref(),
            Some("\\n")
        );

        for (lang, src, expected) in [
            (
                tree_sitter_rust::LANGUAGE.into(),
                r##"const A: &str = "hi\n"; const B: &str = r#"raw "q""#;"##,
                &["hi\n", "raw \"q\""][..],
            ),
            (
                tree_sitter_python::LANGUAGE.into(),
                "x = r\"foo\\n\"\n",
                &["foo\\n"][..],
            ),
            (
                tree_sitter_go::LANGUAGE.into(),
                "package p\nvar r = `a\\nb`\n",
                &["a\\nb"][..],
            ),
            (
                tree_sitter_c_sharp::LANGUAGE.into(),
                "class S { string a = @\"a \"\"b\"\"\"; string b = \"\"\"hello\"\"\"; }\n",
                &["a \"b\"", "hello"][..],
            ),
        ] {
            assert_eq!(decode_all(lang, src), expected, "{src}");
        }
    }
}
