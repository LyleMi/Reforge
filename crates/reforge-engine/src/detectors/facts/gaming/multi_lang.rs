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

pub(super) fn detect_code_line_golf(family: LanguageFamily, trimmed: &str) -> Option<String> {
    if trimmed.starts_with(['/', '*', '#']) {
        return None;
    }
    let code = strip_code_line_literals_and_comments_for_family(trimmed, Some(family));
    let code_trimmed = code.trim();
    if code_trimmed.is_empty() {
        return None;
    }

    detect_packed_statements(code_trimmed)
        .or_else(|| detect_packed_single_line_function(code_trimmed))
        .or_else(|| detect_packed_jsx(family, trimmed))
        .or_else(|| detect_dense_wide_code(code_trimmed))
}

fn detect_packed_jsx(family: LanguageFamily, trimmed: &str) -> Option<String> {
    if family != LanguageFamily::JavaScriptTypeScript || trimmed.len() < MIN_PACKED_JSX_LINE_CHARS {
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

fn detect_packed_statements(code: &str) -> Option<String> {
    if is_type_declaration_line(code) {
        return None;
    }
    let count = count_top_level_statements(code);
    let compact_len = non_whitespace_len(code);
    if count >= 3 || (count == 2 && compact_len >= MIN_TWO_STMT_GOLF_CHARS) {
        return Some(format!(
            "line packs {count} semicolon-separated statements onto one line"
        ));
    }
    None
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
    let bytes = raw_line.as_bytes();
    let mut count = 0;
    let mut idx = 0;
    while idx + 1 < bytes.len() {
        if bytes[idx] == b'<' && bytes[idx + 1].is_ascii_alphabetic() {
            count += 1;
        }
        idx += 1;
    }
    count
}

pub(super) fn detect_rust_silent_swallow(lines: &[&str], index: usize) -> Option<String> {
    let trimmed = lines[index].trim();
    if trimmed.starts_with("//") || trimmed.starts_with("/*") {
        return None;
    }
    let code =
        strip_code_line_literals_and_comments_for_family(trimmed, Some(LanguageFamily::Rust));
    let compact: String = code.chars().filter(|ch| !ch.is_whitespace()).collect();
    if compact.contains("Err(_)=>{}") || compact.contains("Err(_)=>()") {
        if line_has_substantive_comment(trimmed) {
            return None;
        }
        return Some("Rust `Err(_)` match arm silently discards errors without explanation".into());
    }
    if compact.ends_with("Err(_)=>{")
        && !line_has_substantive_comment(trimmed)
        && rust_braced_arm_is_silent(lines, index)
    {
        return Some("Rust `Err(_)` match arm silently discards errors without explanation".into());
    }
    None
}

fn line_has_substantive_comment(raw_line: &str) -> bool {
    if let Some((_, comment)) = raw_line.split_once("//")
        && is_substantive_comment(comment)
    {
        return true;
    }
    if let Some((_, rest)) = raw_line.split_once("/*") {
        let comment = rest.split("*/").next().unwrap_or(rest);
        if is_substantive_comment(comment) {
            return true;
        }
    }
    false
}

fn rust_braced_arm_is_silent(lines: &[&str], index: usize) -> bool {
    for line in lines.iter().skip(index + 1).take(6) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "}" || trimmed == "}," {
            return true;
        }
        if trimmed.starts_with("//") || trimmed.starts_with("/*") {
            if is_substantive_comment(trimmed) {
                return false;
            }
            continue;
        }
        return false;
    }
    false
}
