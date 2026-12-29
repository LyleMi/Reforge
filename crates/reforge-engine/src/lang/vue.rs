use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum VueScriptLanguage {
    JavaScript,
    TypeScript,
    Tsx,
}

pub(crate) fn vue_script_source(path: &Path, source: &str) -> Option<String> {
    (path.extension().and_then(|extension| extension.to_str()) == Some("vue"))
        .then(|| extract_vue_scripts(source))
}

pub(super) fn vue_script_language(source: &str) -> VueScriptLanguage {
    let bytes = source.as_bytes();
    let mut language = VueScriptLanguage::JavaScript;
    let mut search_start = 0;

    while let Some((tag_start, tag_end)) = find_script_open_tag(bytes, search_start) {
        if let Some(value) = tag_attribute_value(&source[tag_start..tag_end], "lang") {
            language = language.max(match value.trim().to_ascii_lowercase().as_str() {
                "ts" | "typescript" => VueScriptLanguage::TypeScript,
                "tsx" => VueScriptLanguage::Tsx,
                _ => VueScriptLanguage::JavaScript,
            });
        }
        search_start = ScriptCloseScanner::find(bytes, tag_end)
            .and_then(|close_start| find_tag_end(bytes, close_start + b"</script".len()))
            .unwrap_or(tag_end);
    }

    language
}

fn extract_vue_scripts(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut extracted = bytes
        .iter()
        .map(|byte| {
            if matches!(byte, b'\r' | b'\n') {
                *byte
            } else {
                b' '
            }
        })
        .collect::<Vec<_>>();
    let mut search_start = 0;

    while let Some((_tag_start, content_start)) = find_script_open_tag(bytes, search_start) {
        let Some(content_end) = ScriptCloseScanner::find(bytes, content_start) else {
            break;
        };
        extracted[content_start..content_end].copy_from_slice(&bytes[content_start..content_end]);
        search_start = find_tag_end(bytes, content_end + b"</script".len()).unwrap_or(bytes.len());
    }

    String::from_utf8(extracted).expect("masking Vue source preserves UTF-8")
}

fn find_script_open_tag(bytes: &[u8], mut cursor: usize) -> Option<(usize, usize)> {
    while cursor < bytes.len() {
        if bytes[cursor..].starts_with(b"<!--") {
            cursor = find_bytes(bytes, b"-->", cursor + 4)
                .map(|end| end + 3)
                .unwrap_or(bytes.len());
            continue;
        }
        if matches_tag_at(bytes, cursor, b"<script") {
            let tag_end = find_tag_end(bytes, cursor + b"<script".len())?;
            return Some((cursor, tag_end));
        }
        cursor += 1;
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanMode {
    Code,
    SingleQuote,
    DoubleQuote,
    Template,
    LineComment,
    BlockComment,
}

struct ScriptCloseScanner<'a> {
    bytes: &'a [u8],
    pos: usize,
    mode: ScanMode,
    template_braces: Vec<usize>,
}

impl<'a> ScriptCloseScanner<'a> {
    fn find(bytes: &'a [u8], start: usize) -> Option<usize> {
        let mut scanner = Self {
            bytes,
            pos: start,
            mode: ScanMode::Code,
            template_braces: Vec::new(),
        };
        while scanner.pos < scanner.bytes.len() {
            match scanner.mode {
                ScanMode::Code => {
                    if let Some(found) = scanner.step_code() {
                        return Some(found);
                    }
                }
                ScanMode::SingleQuote => scanner.step_quoted(b'\''),
                ScanMode::DoubleQuote => scanner.step_quoted(b'"'),
                ScanMode::Template => scanner.step_template(),
                ScanMode::LineComment | ScanMode::BlockComment => scanner.step_comment(),
            }
        }
        None
    }

    fn step_code(&mut self) -> Option<usize> {
        if matches_tag_at(self.bytes, self.pos, b"</script") {
            return Some(self.pos);
        }
        let rest = &self.bytes[self.pos..];
        if rest.starts_with(b"//") {
            self.mode = ScanMode::LineComment;
            self.pos += 2;
            return None;
        }
        if rest.starts_with(b"/*") {
            self.mode = ScanMode::BlockComment;
            self.pos += 2;
            return None;
        }
        match rest[0] {
            b'\'' => self.mode = ScanMode::SingleQuote,
            b'"' => self.mode = ScanMode::DoubleQuote,
            b'`' => self.mode = ScanMode::Template,
            b'{' => {
                if let Some(depth) = self.template_braces.last_mut() {
                    *depth += 1;
                }
            }
            b'}' => self.close_template_brace(),
            _ => {}
        }
        self.pos += 1;
        None
    }

    fn close_template_brace(&mut self) {
        let Some(depth) = self.template_braces.last_mut() else {
            return;
        };
        if *depth == 0 {
            self.template_braces.pop();
            self.mode = ScanMode::Template;
        } else {
            *depth -= 1;
        }
    }

    fn step_quoted(&mut self, delimiter: u8) {
        let byte = self.bytes[self.pos];
        if byte == b'\\' {
            if self.bytes.get(self.pos + 1) == Some(&b'\r')
                && self.bytes.get(self.pos + 2) == Some(&b'\n')
            {
                self.pos += 3;
            } else {
                self.pos = (self.pos + 2).min(self.bytes.len());
            }
            return;
        }
        if byte == delimiter || byte == b'\n' {
            self.mode = ScanMode::Code;
        }
        self.pos += 1;
    }

    fn step_template(&mut self) {
        let rest = &self.bytes[self.pos..];
        if rest[0] == b'\\' {
            self.pos = (self.pos + 2).min(self.bytes.len());
            return;
        }
        if rest.starts_with(b"${") {
            self.template_braces.push(0);
            self.mode = ScanMode::Code;
            self.pos += 2;
            return;
        }
        if rest[0] == b'`' {
            self.mode = ScanMode::Code;
        }
        self.pos += 1;
    }

    fn step_comment(&mut self) {
        let rest = &self.bytes[self.pos..];
        if self.mode == ScanMode::LineComment {
            if rest[0] == b'\n' {
                self.mode = ScanMode::Code;
            }
            self.pos += 1;
        } else if rest.starts_with(b"*/") {
            self.mode = ScanMode::Code;
            self.pos += 2;
        } else {
            self.pos += 1;
        }
    }
}

fn matches_tag_at(haystack: &[u8], pos: usize, needle: &[u8]) -> bool {
    haystack
        .get(pos..pos + needle.len())
        .is_some_and(|window| window.eq_ignore_ascii_case(needle))
        && haystack
            .get(pos + needle.len())
            .is_none_or(|byte| byte.is_ascii_whitespace() || matches!(byte, b'>' | b'/'))
}

fn find_bytes(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    haystack
        .get(start..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| start + offset)
}

fn tag_attribute_value<'a>(tag: &'a str, attribute: &str) -> Option<&'a str> {
    let mut remaining = tag.get(b"<script".len()..)?;

    loop {
        remaining = remaining.trim_start_matches(|ch: char| ch.is_ascii_whitespace() || ch == '/');
        if remaining.is_empty() || remaining.starts_with('>') {
            return None;
        }

        let name_end = remaining
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':' | '.')))
            .unwrap_or(remaining.len());
        if name_end == 0 {
            let advance = remaining.chars().next().map_or(1, char::len_utf8);
            remaining = &remaining[advance..];
            continue;
        }
        let name = &remaining[..name_end];
        remaining = remaining[name_end..].trim_start();

        let Some(after_equals) = remaining.strip_prefix('=') else {
            continue;
        };
        let (value, rest) = split_tag_attribute_value(after_equals.trim_start())?;

        if name.eq_ignore_ascii_case(attribute) {
            return Some(value);
        }
        remaining = rest;
    }
}

fn split_tag_attribute_value(value: &str) -> Option<(&str, &str)> {
    let Some(quote @ ('\'' | '"')) = value.chars().next() else {
        let end = value
            .find(|character: char| character.is_ascii_whitespace() || character == '>')
            .unwrap_or(value.len());
        return Some((&value[..end], &value[end..]));
    };
    let content = &value[quote.len_utf8()..];
    let end = content.find(quote)?;
    Some((&content[..end], &content[end + quote.len_utf8()..]))
}

fn find_tag_end(source: &[u8], start: usize) -> Option<usize> {
    let mut quote = None;
    for (offset, byte) in source.get(start..)?.iter().copied().enumerate() {
        match (quote, byte) {
            (None, b'\'' | b'"') => quote = Some(byte),
            (Some(opening), closing) if opening == closing => quote = None,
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
    fn extracts_vue_scripts_while_preserving_offsets_and_lines() {
        let source = "<template><div>ignored</div></template>\n<script setup lang=\"ts\">\nfunction helper() { return 1; }\n</script>\n<style>.x { color: red }</style>";
        let extracted = vue_script_source(Path::new("Component.vue"), source).unwrap();

        assert_eq!(extracted.len(), source.len());
        assert_eq!(extracted.lines().count(), source.lines().count());
        assert!(extracted.contains("function helper()"));
        assert!(!extracted.contains("ignored"));
    }

    #[test]
    fn selects_vue_parser_from_script_language() {
        let cases = [
            ("<script>const value = 1</script>", "javascript"),
            ("<script setup lang='TS'></script>", "typescript"),
            ("<SCRIPT LANG = \"tsx\"></SCRIPT>", "tsx"),
        ];

        for (source, expected) in cases {
            let actual = match vue_script_language(source) {
                VueScriptLanguage::JavaScript => "javascript",
                VueScriptLanguage::TypeScript => "typescript",
                VueScriptLanguage::Tsx => "tsx",
            };
            assert_eq!(actual, expected, "{source}");
        }
    }

    #[test]
    fn parses_vue_typescript_generic_arrows_as_typescript() {
        let source = r#"<template><div>{{ identity('value') }}</div></template>
<script setup lang="ts">
const identity = <T>(value: T): T => value;
</script>"#;
        assert_eq!(vue_script_language(source), VueScriptLanguage::TypeScript);
        let extracted = vue_script_source(Path::new("Component.vue"), source).unwrap();
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
            .unwrap();
        let tree = parser.parse(&extracted, None).unwrap();

        assert!(
            !tree.root_node().has_error(),
            "{}",
            tree.root_node().to_sexp()
        );
    }

    #[test]
    fn ignores_elements_whose_names_only_start_with_script() {
        let source =
            "<template><scripture>text</scripture></template>\n<script>const value = 1</script>";
        let extracted = vue_script_source(Path::new("Component.vue"), source).unwrap();

        assert!(!extracted.contains("text"));
        assert!(extracted.contains("const value = 1"));
    }

    #[test]
    fn vue_script_extraction_ignores_html_comments_and_closing_tag_strings() {
        let source = r#"<!-- <script lang="tsx">const fake = 1;</script> -->
<template><div>ok</div></template>
<script lang="ts">
const closing = "</script>";
const single = '</script>';
const tpl = `</script>`;
// </script>
/* </script> */
function realHelper(): number { return 42; }
</script>"#;
        assert_eq!(vue_script_language(source), VueScriptLanguage::TypeScript);
        let extracted = vue_script_source(Path::new("App.vue"), source).unwrap();
        assert_eq!(extracted.len(), source.len());
        assert!(!extracted.contains("const fake"));
        assert!(extracted.contains("function realHelper"));
    }

    #[test]
    fn handles_non_ascii_chars_in_script_tag_without_panicking() {
        let source = "<script 注释 lang=\"ts\">\nconst value: number = 1;\n</script>\n";
        assert_eq!(vue_script_language(source), VueScriptLanguage::TypeScript);
        let extracted = vue_script_source(Path::new("Utf8.vue"), source).unwrap();
        assert!(extracted.contains("const value: number = 1;"));
    }
}
