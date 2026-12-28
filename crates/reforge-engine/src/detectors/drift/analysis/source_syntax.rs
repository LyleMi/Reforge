use crate::detectors::concepts::normalize_word;

use super::constants::CONFIG_KEY_WORDS;
use super::naming::{contains_any, strip_line_comment};

pub(in crate::detectors::drift) fn function_or_class_name(line: &str) -> Option<String> {
    let line = strip_declaration_modifiers(strip_line_comment(line).trim());

    if let Some(rest) = line.strip_prefix("func ") {
        return identifier_before_any(go_function_name_start(rest), &['(', '[', ' ']);
    }
    for (prefix, delimiters) in [
        ("def ", &['(', '{', '[', ':', ' '][..]),
        ("theorem ", &['(', '{', '[', ':', ' '][..]),
        ("lemma ", &['(', '{', '[', ':', ' '][..]),
        ("abbrev ", &['(', '{', '[', ':', ' '][..]),
        ("opaque ", &['(', '{', '[', ':', ' '][..]),
        ("class ", &['(', ':', '{', '<', ' '][..]),
        ("fn ", &['(', '<', ' '][..]),
        ("function ", &['(', '<', ' '][..]),
    ] {
        if let Some(rest) = line.strip_prefix(prefix) {
            return identifier_before_any(rest, delimiters);
        }
    }

    callable_binding_name(line)
}

fn strip_declaration_modifiers(mut line: &str) -> &str {
    loop {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("pub(")
            && let Some((_, after)) = rest.split_once(')')
        {
            line = after;
            continue;
        }
        let next = [
            "export default ",
            "export ",
            "pub ",
            "default ",
            "async ",
            "unsafe ",
            "static ",
            "abstract ",
            "final ",
            "sealed ",
            "public ",
            "private ",
            "protected ",
            "internal ",
            "data ",
            "noncomputable ",
            "partial ",
            "nonrec ",
            "scoped ",
            "local ",
        ]
        .iter()
        .find_map(|prefix| trimmed.strip_prefix(prefix))
        .or_else(|| {
            trimmed.strip_prefix("const ").filter(|rest| {
                rest.trim_start().starts_with("fn ") || rest.trim_start().starts_with("unsafe ")
            })
        });
        if let Some(rest) = next {
            line = rest;
        } else {
            return trimmed;
        }
    }
}

fn go_function_name_start(rest: &str) -> &str {
    if !rest.trim_start().starts_with('(') {
        return rest;
    }
    rest.find(')')
        .and_then(|position| rest.get(position + 1..))
        .unwrap_or(rest)
        .trim_start()
}

fn callable_binding_name(line: &str) -> Option<String> {
    for prefix in ["const ", "let ", "var "] {
        let Some(rest) = line.strip_prefix(prefix) else {
            continue;
        };
        let Some(name) = identifier_before_any(rest, &['=', ':']) else {
            continue;
        };
        if rest.contains("=>") || rest.contains("function") {
            return Some(name);
        }
    }
    None
}

pub(in crate::detectors::drift) fn type_start(line: &str) -> Option<(String, bool)> {
    let trimmed = strip_declaration_modifiers(strip_line_comment(line).trim());

    if let Some(rest) = trimmed.strip_prefix("struct ") {
        if trimmed.ends_with(';') {
            return None;
        }
        return identifier_before_any(rest, &['{', '<', ' ', '(']).map(|name| (name, true));
    }
    if let Some(rest) = trimmed.strip_prefix("interface ") {
        return identifier_before_any(rest, &['{', '<', ' ']).map(|name| (name, true));
    }
    if let Some(rest) = trimmed.strip_prefix("type ") {
        if rest.contains(" struct ") || rest.ends_with(" struct") || rest.contains(" struct{") {
            return identifier_before_any(rest, &[' ', '[']).map(|name| (name, true));
        }
        if rest.contains("= {") || rest.contains("={") {
            return identifier_before_any(rest, &['=', '<', ' ']).map(|name| (name, true));
        }
    }
    if let Some(rest) = trimmed.strip_prefix("structure ") {
        return identifier_before_any(rest, &['(', '{', '[', ':', ' ']).map(|name| (name, false));
    }
    if let Some(rest) = trimmed.strip_prefix("class ") {
        return identifier_before_any(rest, &['(', ':', '{', '<', ' ']).map(|name| {
            let braced = trimmed.contains('{');
            (name, braced)
        });
    }

    None
}

pub(in crate::detectors::drift) fn field_names_from_line(line: &str) -> Vec<String> {
    strip_line_comment(line)
        .split([',', ';'])
        .filter_map(field_name_from_segment)
        .collect()
}

pub(in crate::detectors::drift) fn self_field_names_from_line(line: &str) -> Vec<String> {
    strip_line_comment(line)
        .split([',', ';'])
        .filter_map(|segment| self_field_name(normalized_field_segment(segment)))
        .collect()
}

pub(in crate::detectors::drift) fn code_without_quoted_literals(line: &str) -> String {
    let mut output = String::with_capacity(line.len());
    let mut state = QuoteMaskState::default();
    for character in line.chars() {
        output.push(state.mask(character));
    }
    output
}

#[derive(Default)]
struct QuoteMaskState {
    quote: Option<char>,
    escaped: bool,
}

impl QuoteMaskState {
    fn mask(&mut self, character: char) -> char {
        match (self.escaped, self.quote, character) {
            (true, _, _) => {
                self.escaped = false;
                ' '
            }
            (false, Some(_), '\\') => {
                self.escaped = true;
                ' '
            }
            (false, Some(quote), value) if quote == value => {
                self.quote = None;
                ' '
            }
            (false, None, value @ ('"' | '\'' | '`')) => {
                self.quote = Some(value);
                ' '
            }
            (false, Some(_), _) => ' ',
            (false, None, value) => value,
        }
    }
}

pub(in crate::detectors::drift) fn field_name_from_segment(segment: &str) -> Option<String> {
    let segment = normalized_field_segment(segment);
    if is_non_field_segment(segment) {
        return None;
    }

    if let Some(name) = self_field_name(segment) {
        return Some(name);
    }

    let cleaned = strip_field_visibility(segment);

    typed_field_name(cleaned)
        .or_else(|| declaration_field_name(cleaned))
        .map(|name| normalize_word(&name))
}

fn strip_field_visibility(mut segment: &str) -> &str {
    loop {
        let trimmed = segment.trim_start();
        if let Some(rest) = trimmed.strip_prefix("pub(")
            && let Some((_, after)) = rest.split_once(')')
        {
            segment = after;
            continue;
        }
        let next = [
            "pub ",
            "readonly ",
            "private ",
            "protected ",
            "public ",
            "static ",
            "internal ",
        ]
        .iter()
        .find_map(|prefix| trimmed.strip_prefix(prefix));
        if let Some(rest) = next {
            segment = rest;
        } else {
            return trimmed.trim();
        }
    }
}

fn normalized_field_segment(segment: &str) -> &str {
    let mut segment = segment.trim().trim_end_matches(',').trim();
    if let Some((_, after_brace)) = segment.rsplit_once('{') {
        segment = after_brace.trim();
    }
    if let Some((before_brace, _)) = segment.split_once('}') {
        segment = before_brace.trim();
    }
    segment
}

fn is_non_field_segment(segment: &str) -> bool {
    segment.is_empty()
        || segment.starts_with("fn ")
        || segment.starts_with("def ")
        || segment.starts_with("theorem ")
        || segment.starts_with("lemma ")
        || segment.starts_with("abbrev ")
        || segment.starts_with("structure ")
        || segment.starts_with("inductive ")
        || segment.starts_with("async def ")
        || segment.starts_with("func ")
        || segment.starts_with("constructor")
        || segment.starts_with("return ")
}

fn self_field_name(segment: &str) -> Option<String> {
    let position = segment.find("self.")?;
    let rest = &segment[position + "self.".len()..];
    identifier_before_any(rest, &['=', ':', ' ', ')']).map(|name| normalize_word(&name))
}

fn typed_field_name(cleaned: &str) -> Option<String> {
    let name = identifier_before_any(cleaned, &[':', '?'])?;
    (is_valid_field_name(&name) && cleaned.contains(':')).then_some(name)
}

/// Match Go-style `FieldName TypeName` struct field declarations (optionally
/// followed by a Go backtick struct tag) while rejecting arbitrary 2-word
/// statements such as `raise ValueError`, `await foo()`, or `yield item`.
fn declaration_field_name(cleaned: &str) -> Option<String> {
    // Strip optional Go struct tag `` `json:"..."` `` before inspecting tokens.
    let without_tag = cleaned
        .split_once('`')
        .map_or(cleaned, |(before, _)| before)
        .trim();
    if without_tag.contains(['(', ')', '=', '{', '}', ';', '"', '\'']) {
        return None;
    }
    let mut parts = without_tag.split_whitespace();
    let first = parts.next()?;
    let second = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if is_valid_field_name(first) && looks_like_type_token(second) {
        return Some(first.to_string());
    }
    None
}

fn looks_like_type_token(token: &str) -> bool {
    let stripped = token.trim_start_matches(['*', '[', ']']);
    stripped
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
        && stripped.chars().all(|ch| {
            ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '[' | ']' | '<' | '>' | '*')
        })
}

pub(in crate::detectors::drift) fn identifier_before_any(
    rest: &str,
    delimiters: &[char],
) -> Option<String> {
    let position = rest
        .char_indices()
        .find_map(|(index, character)| delimiters.contains(&character).then_some(index))
        .unwrap_or(rest.len());
    let name = rest[..position].trim();
    is_valid_identifier(name).then(|| name.to_string())
}

pub(in crate::detectors::drift) fn is_valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|character| character == '_' || character.is_ascii_alphabetic())
        && chars.all(is_identifier_char)
}

pub(in crate::detectors::drift) fn is_identifier_char(character: char) -> bool {
    character == '_' || character == '-' || character.is_ascii_alphanumeric()
}

pub(in crate::detectors::drift) fn is_valid_field_name(name: &str) -> bool {
    is_valid_identifier(name)
        && !matches!(
            name,
            "if" | "for"
                | "while"
                | "match"
                | "switch"
                | "case"
                | "return"
                | "let"
                | "const"
                | "var"
                | "type"
                | "interface"
                | "class"
                | "struct"
                | "raise"
                | "await"
                | "async"
                | "yield"
                | "throw"
                | "try"
                | "catch"
                | "except"
                | "finally"
                | "else"
                | "elif"
                | "with"
                | "as"
                | "import"
                | "from"
                | "pass"
                | "break"
                | "continue"
                | "assert"
                | "del"
                | "global"
                | "nonlocal"
                | "lambda"
                | "new"
                | "delete"
                | "typeof"
                | "void"
                | "in"
                | "of"
                | "is"
                | "not"
                | "and"
                | "or"
                | "do"
                | "goto"
                | "defer"
                | "go"
                | "select"
                | "chan"
                | "package"
                | "enum"
                | "trait"
                | "impl"
                | "mod"
                | "use"
                | "pub"
                | "fn"
                | "def"
                | "func"
                | "where"
                | "super"
                | "this"
                | "self"
                | "true"
                | "false"
                | "null"
                | "none"
                | "nil"
        )
}

pub(in crate::detectors::drift) fn string_literals(line: &str) -> Vec<String> {
    let mut literals = Vec::new();
    let mut chars = line.char_indices().peekable();

    while let Some((start, character)) = chars.next() {
        if !matches!(character, '"' | '\'' | '`') {
            continue;
        }

        let quote = character;
        let mut escaped = false;
        let mut end = None;
        for (index, current) in chars.by_ref() {
            if escaped {
                escaped = false;
                continue;
            }
            if current == '\\' {
                escaped = true;
                continue;
            }
            if current == quote {
                end = Some(index);
                break;
            }
        }

        if let Some(end) = end
            && let Some(literal) = line.get(start + quote.len_utf8()..end)
        {
            literals.push(literal.to_string());
        }
    }

    literals
}

pub(in crate::detectors::drift) fn constant_keys(line: &str) -> Vec<String> {
    let trimmed = strip_line_comment(line).trim();
    let lowered = trimmed.to_ascii_lowercase();
    if !contains_any(&lowered, &["const ", "static ", "const_", "public const"]) {
        return Vec::new();
    }

    trimmed
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .filter(|part| is_config_key(part))
        .map(ToString::to_string)
        .collect()
}

pub(in crate::detectors::drift) fn is_config_key(value: &str) -> bool {
    if value.len() < 4 {
        return false;
    }
    if value.starts_with('/') {
        return value.matches('/').count() >= 2 && !value.contains(' ');
    }

    let upperish = value.chars().all(|character| {
        character.is_ascii_uppercase() || character.is_ascii_digit() || character == '_'
    });
    if !upperish || !value.contains('_') {
        return false;
    }

    let lowered = value.to_ascii_lowercase();
    CONFIG_KEY_WORDS
        .iter()
        .any(|word| lowered.split('_').any(|part| part == *word))
}
