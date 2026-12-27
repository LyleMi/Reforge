use crate::detectors::facts::context::strip_code_line_literals_and_comments_for_family;
use crate::lang::LanguageFamily;

const MAX_COMPACT_CODE_CHARS: usize = 200;
const MIN_DENSE_CONTROL_MARKERS: usize = 3;
const MIN_PACKED_JSX_LINE_CHARS: usize = 160;
const MIN_PACKED_JSX_TAGS: usize = 5;
const MIN_TWO_STMT_GOLF_CHARS: usize = 60;

pub(super) const VACUOUS_EXCUSE_WORDS: &[&str] = &[
    "fix", "ignore", "ignored", "ok", "okay", "tmp", "temp", "todo", "hack", "lint", "wip", "noop",
    "pass", "suppress", "silence", "bypass", "disabled", "skip",
];

pub(super) fn is_substantive_comment(comment_text: &str) -> bool {
    let words: Vec<&str> = comment_text
        .trim_matches(|ch: char| {
            ch.is_whitespace() || matches!(ch, '#' | '/' | '*' | '-' | ':' | ';' | '!' | '.')
        })
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() {
        return false;
    }
    if words.len() == 1 && is_vacuous_word(words[0]) {
        return false;
    }
    words.iter().any(|word| !is_vacuous_word(word))
}

pub(super) fn is_vacuous_word(word: &str) -> bool {
    VACUOUS_EXCUSE_WORDS
        .iter()
        .any(|vacuous| word.eq_ignore_ascii_case(vacuous))
}

pub(super) fn detect_code_line_golf(
    family: LanguageFamily,
    path: &str,
    trimmed: &str,
) -> Option<String> {
    if trimmed.starts_with(['/', '*', '#']) {
        return None;
    }
    let code = strip_code_line_literals_and_comments_for_family(trimmed, Some(family));
    let code_trimmed = code.trim();
    if code_trimmed.is_empty() {
        return None;
    }

    detect_packed_statements(family, code_trimmed)
        .or_else(|| detect_packed_single_line_function(code_trimmed))
        .or_else(|| detect_packed_jsx(family, path, trimmed))
        .or_else(|| detect_dense_wide_code(code_trimmed))
}

fn detect_packed_jsx(family: LanguageFamily, path: &str, trimmed: &str) -> Option<String> {
    if family != LanguageFamily::JavaScriptTypeScript
        || !is_jsx_path(path)
        || trimmed.len() < MIN_PACKED_JSX_LINE_CHARS
        || is_type_declaration_line(trimmed)
    {
        return None;
    }
    let tags = count_jsx_open_tags(trimmed);
    (tags >= MIN_PACKED_JSX_TAGS).then(|| {
        format!(
            "compressed single-line JSX packs {tags} tags onto a {}-character line",
            trimmed.len()
        )
    })
}

fn is_jsx_path(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tsx") || ext.eq_ignore_ascii_case("jsx"))
}

fn detect_dense_wide_code(code_trimmed: &str) -> Option<String> {
    let compact_len = non_whitespace_len(code_trimmed);
    let dense = compact_len >= MAX_COMPACT_CODE_CHARS
        && count_control_markers(code_trimmed) >= MIN_DENSE_CONTROL_MARKERS;
    dense.then(|| {
        format!("single code line packs {compact_len} non-string code characters with dense control flow")
    })
}

fn non_whitespace_len(code: &str) -> usize {
    code.chars().filter(|ch| !ch.is_whitespace()).count()
}

fn count_control_markers(code: &str) -> usize {
    let mut total = 0;
    for token in ["=>", "&&", "||", "?", ";", "return ", "if ", "else "] {
        total += code.matches(token).count();
    }
    total
}

fn detect_packed_statements(family: LanguageFamily, code: &str) -> Option<String> {
    if is_type_declaration_line(code) {
        return None;
    }
    let count = count_top_level_statements_for_family(family, code);
    let compact_len = non_whitespace_len(code);
    if count >= 3 || (count == 2 && compact_len >= MIN_TWO_STMT_GOLF_CHARS) {
        return Some(format!(
            "line packs {count} semicolon-separated statements onto one line"
        ));
    }
    None
}

fn count_top_level_statements_for_family(family: LanguageFamily, code: &str) -> usize {
    if family == LanguageFamily::Go {
        return count_go_top_level_statements(code);
    }
    count_top_level_statements(code)
}

/// Go `for init; cond; post {`, `if init; cond {`, and `switch init; expr {`
/// headers use unparenthesized semicolons before `{`. Ignore those idiomatic
/// header semicolons while still flagging packed statements outside or inside `{}`.
fn count_go_top_level_statements(code: &str) -> usize {
    let trimmed = code.trim();
    let header_body = trimmed
        .strip_prefix("} else ")
        .or_else(|| trimmed.strip_prefix("else "))
        .unwrap_or(trimmed)
        .trim_start();

    let header_semis_allowed = if header_body.starts_with("for ") {
        2usize
    } else if header_body.starts_with("if ") || header_body.starts_with("switch ") {
        1usize
    } else {
        return count_top_level_statements(code);
    };

    let Some(open_brace) = find_top_level_open_brace(header_body) else {
        return 1;
    };
    let header = &header_body[..open_brace];
    let header_semis = count_top_level_semicolons(header);
    if header_semis > header_semis_allowed {
        return count_top_level_statements(code);
    }
    let after_brace = header_body[open_brace + 1..].trim();
    if after_brace.is_empty() {
        return 1;
    }
    let inner = after_brace.strip_suffix('}').unwrap_or(after_brace).trim();
    if inner.is_empty() {
        return 1;
    }
    count_top_level_statements(inner)
}

fn find_top_level_open_brace(code: &str) -> Option<usize> {
    let mut paren_depth: usize = 0;
    let mut bracket_depth: usize = 0;
    for (idx, ch) in code.char_indices() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            '{' if paren_depth == 0 && bracket_depth == 0 => return Some(idx),
            _ => {}
        }
    }
    None
}

fn count_top_level_semicolons(code: &str) -> usize {
    let mut paren_depth: usize = 0;
    let mut bracket_depth: usize = 0;
    let mut count = 0;
    for ch in code.chars() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            ';' if paren_depth == 0 && bracket_depth == 0 => count += 1,
            _ => {}
        }
    }
    count
}

fn detect_packed_single_line_function(code: &str) -> Option<String> {
    let looks_like_fn = code.starts_with("fn ")
        || code.starts_with("pub fn ")
        || code.starts_with("pub(crate) fn ")
        || code.starts_with("function ")
        || code.starts_with("export function ")
        || code.starts_with("async function ")
        || code.starts_with("export async function ");
    if !looks_like_fn || non_whitespace_len(code) < MIN_TWO_STMT_GOLF_CHARS {
        return None;
    }
    let body = extract_braced_function_body(code)?;
    let statements = count_top_level_statements(body);
    if statements >= 2 {
        return Some(format!(
            "single-line function packs {statements} statements into one line"
        ));
    }
    None
}

fn extract_braced_function_body(code: &str) -> Option<&str> {
    let close_paren = code.find(')')?;
    let tail = &code[close_paren + 1..];
    let body_start = find_body_open_brace(tail)?;
    let inner = &tail[body_start + 1..];
    let body_end = inner.rfind('}')?;
    Some(inner[..body_end].trim())
}

fn find_body_open_brace(tail: &str) -> Option<usize> {
    let trimmed = tail.trim_start();
    if !trimmed.starts_with(':') {
        return tail.find('{');
    }
    let offset = tail.len() - trimmed.len();
    let end_of_type = find_annotated_type_end(trimmed)?;
    let rest = &trimmed[end_of_type..];
    rest.find('{').map(|pos| offset + end_of_type + pos)
}

fn find_annotated_type_end(trimmed: &str) -> Option<usize> {
    let mut depth: usize = 0;
    for (idx, ch) in trimmed.char_indices() {
        match ch {
            '{' | '<' | '(' | '[' => depth += 1,
            '}' | '>' | ')' | ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && ch == '}' {
                    return Some(idx + 1);
                }
            }
            _ => {}
        }
    }
    Some(0)
}

fn is_type_declaration_line(code: &str) -> bool {
    code.starts_with("type ")
        || code.starts_with("export type ")
        || code.starts_with("interface ")
        || code.starts_with("export interface ")
        || code.starts_with('|')
}

fn count_top_level_statements(code: &str) -> usize {
    let mut paren_depth: usize = 0;
    let mut bracket_depth: usize = 0;
    let mut brace_depth: usize = 0;
    let mut count = 0;
    let mut current = String::new();

    for ch in code.chars() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            ';' if paren_depth == 0 && bracket_depth == 0 && brace_depth == 0 => {
                if is_executable_segment(&current) {
                    count += 1;
                }
                current.clear();
                continue;
            }
            _ => {}
        }
        current.push(ch);
    }
    if is_executable_segment(&current) {
        count += 1;
    }
    count
}

fn is_executable_segment(segment: &str) -> bool {
    let trimmed = segment.trim();
    !trimmed.is_empty()
        && !trimmed
            .chars()
            .all(|ch| matches!(ch, '{' | '}' | ')' | ']' | ',' | ';'))
}

fn count_jsx_open_tags(raw_line: &str) -> usize {
    let code = strip_code_line_literals_and_comments_for_family(
        raw_line,
        Some(LanguageFamily::JavaScriptTypeScript),
    );
    let bytes = code.as_bytes();
    let mut count = 0;
    let mut idx = 0;
    while idx + 1 < bytes.len() {
        if bytes[idx] == b'<'
            && bytes[idx + 1].is_ascii_alphabetic()
            && is_jsx_tag_position(&code, bytes, idx)
        {
            count += 1;
        }
        idx += 1;
    }
    count
}

fn is_jsx_tag_position(code: &str, bytes: &[u8], lt_idx: usize) -> bool {
    // Reject TS generic type arguments (`Record<string, Map<...>>`, `fn<T>(...)`).
    if lt_idx > 0 {
        let prev = bytes[lt_idx - 1];
        if prev.is_ascii_alphanumeric() || matches!(prev, b'_' | b'$' | b'?') {
            return false;
        }
    }
    // Parse tag name `[A-Za-z][A-Za-z0-9_.:-]*`.
    let mut end = lt_idx + 1;
    while end < bytes.len()
        && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'.' | b':' | b'-'))
    {
        end += 1;
    }
    let Some(&after) = bytes.get(end) else {
        return false;
    };
    // Reject TS generic parameter lists like `<T, U>` or `<T extends Foo>`.
    if !matches!(after, b'>' | b'/' | b' ' | b'\t') {
        return false;
    }
    if after.is_ascii_whitespace() && code[end..].trim_start().starts_with("extends ") {
        return false;
    }
    true
}
