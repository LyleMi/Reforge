use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VueScriptLanguage {
    JavaScript,
    TypeScript,
    Tsx,
}

pub(crate) fn is_vue_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("vue"))
}

pub(crate) fn vue_script_source(path: &Path, source: &str) -> Option<String> {
    is_vue_path(path).then(|| extract_vue_scripts(source))
}

/// Returns `true` when `source` contains a Vue SFC block tag (`<script`, `</script`,
/// `<template`, or `<style`) outside HTML comments.
pub(crate) fn has_vue_sfc_tag(source: &str) -> bool {
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"<!--") {
            i = skip_html_comment(bytes, i);
            continue;
        }
        if matches_tag_at(bytes, i, b"<script")
            || matches_tag_at(bytes, i, b"</script")
            || matches_tag_at(bytes, i, b"<template")
            || matches_tag_at(bytes, i, b"<style")
        {
            return true;
        }
        i += 1;
    }
    false
}

fn for_each_vue_script_block(
    bytes: &[u8],
    mut pos: usize,
    mut on_block: impl FnMut(usize, usize, usize),
) {
    while let Some((tag_start, content_start)) = find_script_open_tag(bytes, pos) {
        let Some(content_end) = find_script_close(bytes, content_start) else {
            on_block(tag_start, content_start, bytes.len());
            break;
        };
        on_block(tag_start, content_start, content_end);
        pos = find_tag_end(bytes, content_end + b"</script".len()).unwrap_or(bytes.len());
    }
}

pub(super) fn vue_script_language(source: &str) -> VueScriptLanguage {
    let bytes = source.as_bytes();
    if leading_unmatched_script_close(bytes).is_some() {
        return VueScriptLanguage::Tsx;
    }
    let (mut saw_script, mut saw_ts, mut saw_jsx) = (false, false, false);
    for_each_vue_script_block(bytes, 0, |tag_start, tag_end, _| {
        saw_script = true;
        if let Some(value) = tag_attribute_value(&source[tag_start..tag_end], "lang") {
            match value.trim().to_ascii_lowercase().as_str() {
                "ts" | "typescript" => saw_ts = true,
                "jsx" => saw_jsx = true,
                "tsx" => {
                    saw_ts = true;
                    saw_jsx = true;
                }
                _ => {}
            }
        }
    });
    match (saw_script, saw_ts, saw_jsx) {
        (false, _, _) | (true, true, true) => VueScriptLanguage::Tsx,
        (true, true, false) => VueScriptLanguage::TypeScript,
        (true, false, _) => VueScriptLanguage::JavaScript,
    }
}

fn extract_vue_scripts(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out: Vec<u8> = bytes
        .iter()
        .map(|&b| if matches!(b, b'\r' | b'\n') { b } else { b' ' })
        .collect();
    let mut search_start = 0;

    if let Some(close_start) = leading_unmatched_script_close(bytes) {
        out[..close_start].copy_from_slice(&bytes[..close_start]);
        search_start = find_tag_end(bytes, close_start + b"</script".len()).unwrap_or(bytes.len());
    }

    for_each_vue_script_block(bytes, search_start, |_, start, end| {
        out[start..end].copy_from_slice(&bytes[start..end]);
    });
    String::from_utf8(out).expect("masking Vue source preserves UTF-8")
}

/// If a partial `.vue` diff hunk starts mid-`<script>` and reaches an unmatched `</script>`
/// before any opening `<script>`, return the byte offset of that `</script` tag.
fn leading_unmatched_script_close(bytes: &[u8]) -> Option<usize> {
    let mut lead = 0;
    while lead < bytes.len() {
        if bytes[lead].is_ascii_whitespace() {
            lead += 1;
        } else if bytes[lead..].starts_with(b"<!--") {
            lead = skip_html_comment(bytes, lead);
        } else {
            break;
        }
    }
    if matches_tag_at(bytes, lead, b"<script")
        || matches_tag_at(bytes, lead, b"<template")
        || matches_tag_at(bytes, lead, b"<style")
    {
        return None;
    }
    let close_start = find_script_close(bytes, lead)?;
    if find_script_open_tag(bytes, lead).is_some_and(|(open, _)| open < close_start) {
        return None;
    }
    Some(close_start)
}

fn find_script_open_tag(bytes: &[u8], mut i: usize) -> Option<(usize, usize)> {
    while i < bytes.len() {
        if bytes[i..].starts_with(b"<!--") {
            i = skip_html_comment(bytes, i);
        } else if matches_tag_at(bytes, i, b"<template") {
            i = skip_template_block(bytes, i);
        } else if matches_tag_at(bytes, i, b"<style") {
            i = skip_style_block(bytes, i);
        } else if matches_tag_at(bytes, i, b"<script") {
            let end = find_tag_end(bytes, i + b"<script".len())?;
            if !is_self_closing_tag(&bytes[i..end]) {
                return Some((i, end));
            }
            i = end;
        } else if bytes[i] == b'<'
            && bytes.get(i + 1).is_some_and(u8::is_ascii_alphabetic)
            && let Some(end) = find_html_opening_tag_end(bytes, i + 1)
        {
            i = end;
        } else {
            i += 1;
        }
    }
    None
}

fn skip_html_comment(bytes: &[u8], start: usize) -> usize {
    find_bytes(bytes, b"-->", start + 4).map_or(bytes.len(), |end| end + 3)
}

fn skip_template_block(bytes: &[u8], start: usize) -> usize {
    let Some(mut i) = find_tag_end(bytes, start + b"<template".len()) else {
        return bytes.len();
    };
    if is_self_closing_tag(&bytes[start..i]) {
        return i;
    }
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        if bytes[i..].starts_with(b"<!--") {
            i = skip_html_comment(bytes, i);
        } else if matches_tag_at(bytes, i, b"<template") {
            let Some(end) = find_tag_end(bytes, i + b"<template".len()) else {
                return bytes.len();
            };
            if !is_self_closing_tag(&bytes[i..end]) {
                depth += 1;
            }
            i = end;
        } else if matches_tag_at(bytes, i, b"</template") {
            i = find_tag_end(bytes, i + b"</template".len()).unwrap_or(bytes.len());
            depth -= 1;
        } else if bytes[i] == b'<'
            && bytes.get(i + 1).is_some_and(u8::is_ascii_alphabetic)
            && let Some(end) = find_html_opening_tag_end(bytes, i + 1)
        {
            i = end;
        } else {
            i += 1;
        }
    }
    i
}

fn find_html_opening_tag_end(bytes: &[u8], mut pos: usize) -> Option<usize> {
    while bytes
        .get(pos)
        .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b':' | b'.'))
    {
        pos += 1;
    }
    let next = *bytes.get(pos)?;
    if !next.is_ascii_whitespace() && !matches!(next, b'>' | b'/') {
        return None;
    }
    let (mut quote, mut expect_val) = (None, false);
    while pos < bytes.len() {
        let b = bytes[pos];
        match quote {
            Some(q) if b == q => {
                quote = None;
                expect_val = false;
            }
            Some(_) => {}
            None => match b {
                b'>' => return Some(pos + 1),
                b'<' => return None,
                b'"' | b'\'' if expect_val => quote = Some(b),
                b'=' => expect_val = true,
                _ if !b.is_ascii_whitespace() => expect_val = false,
                _ => {}
            },
        }
        pos += 1;
    }
    None
}

fn skip_style_block(bytes: &[u8], start: usize) -> usize {
    let Some(mut i) = find_tag_end(bytes, start + b"<style".len()) else {
        return bytes.len();
    };
    if is_self_closing_tag(&bytes[start..i]) {
        return i;
    }
    while i < bytes.len() {
        if bytes[i..].starts_with(b"/*") {
            i = find_bytes(bytes, b"*/", i + 2).map_or(bytes.len(), |end| end + 2);
        } else if matches!(bytes[i], b'"' | b'\'') {
            i = skip_quoted(bytes, i);
        } else if matches_tag_at(bytes, i, b"</style") {
            return find_tag_end(bytes, i + b"</style".len()).unwrap_or(bytes.len());
        } else {
            i += 1;
        }
    }
    bytes.len()
}

fn skip_quoted(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += if bytes.get(i + 1) == Some(&b'\r') && bytes.get(i + 2) == Some(&b'\n') {
                3
            } else {
                2
            };
        } else if bytes[i] == quote || matches!(bytes[i], b'\n' | b'\r') {
            return i + 1;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

/// Comment-, string-, and template-literal-aware `</script` scanner.
fn find_script_close(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut in_template = false;
    let mut template_braces: Vec<usize> = Vec::new();

    while i < bytes.len() {
        if in_template {
            if bytes[i] == b'\\' {
                i += 2;
            } else if bytes[i..].starts_with(b"${") {
                template_braces.push(0);
                in_template = false;
                i += 2;
            } else {
                if bytes[i] == b'`' {
                    in_template = false;
                }
                i += 1;
            }
            continue;
        }
        if matches_tag_at(bytes, i, b"</script") {
            return Some(i);
        }
        let rest = &bytes[i..];
        if rest.starts_with(b"//") {
            i = find_bytes(bytes, b"\n", i + 2).map_or(bytes.len(), |nl| nl + 1);
        } else if rest.starts_with(b"/*") {
            i = find_bytes(bytes, b"*/", i + 2).map_or(bytes.len(), |end| end + 2);
        } else if matches!(bytes[i], b'\'' | b'"') {
            i = skip_quoted(bytes, i);
        } else if bytes[i] == b'`' {
            in_template = true;
            i += 1;
        } else {
            if bytes[i] == b'{' {
                if let Some(depth) = template_braces.last_mut() {
                    *depth += 1;
                }
            } else if bytes[i] == b'}'
                && let Some(depth) = template_braces.last_mut()
            {
                if *depth == 0 {
                    template_braces.pop();
                    in_template = true;
                } else {
                    *depth -= 1;
                }
            }
            i += 1;
        }
    }
    None
}

fn is_self_closing_tag(tag: &[u8]) -> bool {
    tag.strip_suffix(b">")
        .is_some_and(|before| before.trim_ascii_end().ends_with(b"/"))
}

fn matches_tag_at(haystack: &[u8], pos: usize, needle: &[u8]) -> bool {
    haystack
        .get(pos..pos + needle.len())
        .is_some_and(|w| w.eq_ignore_ascii_case(needle))
        && haystack
            .get(pos + needle.len())
            .is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
}

fn find_bytes(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    haystack
        .get(start..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|off| start + off)
}

fn tag_attribute_value<'a>(tag: &'a str, attribute: &str) -> Option<&'a str> {
    let mut rem = tag.get(b"<script".len()..)?;
    loop {
        rem = rem.trim_start_matches(|ch: char| ch.is_ascii_whitespace() || ch == '/');
        if rem.is_empty() || rem.starts_with('>') {
            return None;
        }
        let end = rem
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':' | '.')))
            .unwrap_or(rem.len());
        if end == 0 {
            rem = &rem[rem.chars().next().map_or(1, char::len_utf8)..];
            continue;
        }
        let name = &rem[..end];
        rem = rem[end..].trim_start();
        let Some(after_eq) = rem.strip_prefix('=') else {
            continue;
        };
        let val = after_eq.trim_start();
        let (parsed, rest) = if let Some(q @ ('\'' | '"')) = val.chars().next() {
            let content = &val[q.len_utf8()..];
            let close = content.find(q)?;
            (&content[..close], &content[close + q.len_utf8()..])
        } else {
            let stop = val
                .find(|ch: char| ch.is_ascii_whitespace() || ch == '>')
                .unwrap_or(val.len());
            (&val[..stop], &val[stop..])
        };
        if name.eq_ignore_ascii_case(attribute) {
            return Some(parsed);
        }
        rem = rest;
    }
}

fn find_tag_end(source: &[u8], start: usize) -> Option<usize> {
    let mut quote = None;
    for (offset, b) in source.get(start..)?.iter().copied().enumerate() {
        match (quote, b) {
            (None, b'\'' | b'"') => quote = Some(b),
            (Some(q), c) if q == c => quote = None,
            (None, b'>') => return Some(start + offset + 1),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_vue_language_and_extracts_scripts_preserving_offsets() {
        type Case = (
            &'static str,
            &'static str,
            VueScriptLanguage,
            &'static [&'static str],
            &'static [&'static str],
        );
        let cases: &[Case] = &[
            (
                "Component.vue",
                "<template><div>ignored</div></template>\n<script setup lang=\"ts\">\nfunction helper() { return 1; }\n</script>\n<style>.x { color: red }</style>",
                VueScriptLanguage::TypeScript,
                &["function helper()"],
                &["ignored"],
            ),
            (
                "Component.VUE",
                "<template><scripture>text</scripture></template>\n<script>const v = 1</script>",
                VueScriptLanguage::JavaScript,
                &["const v = 1"],
                &["text"],
            ),
            (
                "App.vue",
                "<!-- <script lang=\"tsx\">const fake = 1;</script> -->\n<script lang=\"ts\">\nconst a = \"</script>\"; const b = `x${`</script>`}`; // </script>\n/* </script> */\nexport const ok = 42;\n</script>",
                VueScriptLanguage::TypeScript,
                &["export const ok = 42;"],
                &["const fake"],
            ),
            (
                "Form.vue",
                "<template><template v-if=\"ok\"><input placeholder=\"</template>\" /></template><p>x<y is Alice's</p></template><script src=\"./ext.ts\" /><script setup lang='TS'>export const after = 7;</script>",
                VueScriptLanguage::TypeScript,
                &["export const after = 7;"],
                &["placeholder", "./ext.ts", "Alice"],
            ),
            (
                "Styled.vue",
                "<style>/* </style> <script>const fake = 1;</script> */ .a { content: \"</style>\"; }</style><SCRIPT LANG = \"tsx\">export const C = () => <div/>;</SCRIPT>",
                VueScriptLanguage::Tsx,
                &["export const C"],
                &["const fake"],
            ),
            (
                "Hunk.vue",
                "const first = 1;\n</script>\n<script lang=\"ts\">\nconst second = 2;\n</script>",
                VueScriptLanguage::Tsx,
                &["const first = 1;", "const second = 2;"],
                &[],
            ),
        ];

        for &(path, source, expected_lang, must_contain, must_exclude) in cases {
            assert_eq!(vue_script_language(source), expected_lang, "{source}");
            let extracted = vue_script_source(Path::new(path), source).unwrap();
            assert_eq!(extracted.len(), source.len(), "{source}");
            assert_eq!(
                extracted.lines().count(),
                source.lines().count(),
                "{source}"
            );
            for needle in must_contain {
                assert!(extracted.contains(needle), "missing {needle:?}");
            }
            for needle in must_exclude {
                assert!(!extracted.contains(needle), "leaked {needle:?}");
            }
        }
        assert!(has_vue_sfc_tag("expect(true).toBe(true);\n</script>\n"));
    }
}
