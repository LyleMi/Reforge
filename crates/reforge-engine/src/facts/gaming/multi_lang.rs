use std::collections::BTreeMap;

use tree_sitter::Node;

use crate::facts::context::FileContext;
use crate::index::ParsedSourceFile;
use crate::lang::LanguageFamily;

use super::{GamingFinding, GamingKind, push_gaming};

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
    let cleaned = comment_text.trim_matches(|ch: char| {
        ch.is_whitespace() || matches!(ch, '#' | '/' | '*' | '-' | ':' | ';' | '!' | '.')
    });
    if cleaned.chars().filter(|ch| !ch.is_ascii() && ch.is_alphanumeric()).count() >= 4 {
        return true;
    }
    let words: Vec<&str> = cleaned
        .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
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

pub(super) fn extract_code_line_golf(
    ctx: &FileContext<'_>,
    parsed: &ParsedSourceFile,
    out: &mut Vec<GamingFinding>,
) {
    let is_go = parsed.family == LanguageFamily::Go;
    let jsx_counts = if is_jsx_path(ctx.path) {
        collect_jsx_tags_per_line(parsed.tree.root_node())
    } else {
        BTreeMap::new()
    };

    for (index, code_line) in ctx.code_lines.iter().enumerate() {
        let code_trimmed = code_line.trim();
        if code_trimmed.is_empty() {
            continue;
        }
        let raw_trimmed = ctx.lines.get(index).map_or("", |line| line.trim());
        let jsx_tags = jsx_counts.get(&index).copied().unwrap_or(0);
        if let Some(msg) = detect_packed_statements(is_go, code_trimmed)
            .or_else(|| detect_packed_single_line_function(code_trimmed))
            .or_else(|| detect_packed_jsx(raw_trimmed, jsx_tags))
            .or_else(|| detect_dense_wide_code(code_trimmed))
        {
            push_gaming(out, GamingKind::LineGolf, ctx.path, index + 1, msg);
        }
    }
}

fn collect_jsx_tags_per_line(root: Node<'_>) -> BTreeMap<usize, usize> {
    let mut counts = BTreeMap::new();
    walk_jsx_tags(root, &mut counts);
    counts
}

fn walk_jsx_tags(node: Node<'_>, counts: &mut BTreeMap<usize, usize>) {
    if matches!(
        node.kind(),
        "jsx_opening_element" | "jsx_self_closing_element"
    ) {
        *counts.entry(node.start_position().row).or_insert(0) += 1;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_jsx_tags(child, counts);
    }
}

fn detect_packed_jsx(raw_trimmed: &str, jsx_tags: usize) -> Option<String> {
    if raw_trimmed.len() < MIN_PACKED_JSX_LINE_CHARS
        || jsx_tags < MIN_PACKED_JSX_TAGS
        || is_type_declaration_line(raw_trimmed)
    {
        return None;
    }
    Some(format!(
        "compressed single-line JSX packs {jsx_tags} tags onto a {}-character line",
        raw_trimmed.len()
    ))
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
    for token in ["=>", "&&", "||", ";", "return ", "if ", "else "] {
        total += code.matches(token).count();
    }
    let bytes = code.as_bytes();
    for (idx, &byte) in bytes.iter().enumerate() {
        if byte != b'?' {
            continue;
        }
        let next = bytes.get(idx + 1).copied();
        let prev = idx.checked_sub(1).and_then(|i| bytes.get(i).copied());
        // Skip optional chaining (`?.`), TS optional params (`?:`), Java wildcards (`<?>`),
        // and Rust `?` propagation followed by `.`/`;`/`,`/`)`/`]`.
        let is_non_ternary = matches!(next, Some(b'.' | b':' | b';' | b',' | b')' | b']' | b'>'))
            && !matches!(prev, Some(b' '));
        if !is_non_ternary {
            total += 1;
        }
    }
    total
}

fn detect_packed_statements(is_go: bool, code: &str) -> Option<String> {
    if is_type_declaration_line(code) {
        return None;
    }
    let count = if is_go {
        count_go_top_level_statements(code)
    } else {
        count_top_level_statements(code)
    };
    let compact_len = non_whitespace_len(code);
    if count >= 3 || (count == 2 && compact_len >= MIN_TWO_STMT_GOLF_CHARS) {
        return Some(format!(
            "line packs {count} semicolon-separated statements onto one line"
        ));
    }
    None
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
        || code.starts_with("async fn ")
        || code.starts_with("pub fn ")
        || code.starts_with("pub async fn ")
        || code.starts_with("pub(crate) fn ")
        || code.starts_with("pub(super) fn ")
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
    let fn_kw_offset = code
        .find("fn ")
        .or_else(|| code.find("function "))
        .unwrap_or(0);
    let after_kw = &code[fn_kw_offset..];
    let open_paren = after_kw.find('(')?;
    let mut depth = 0usize;
    let mut close_paren = None;
    for (idx, ch) in after_kw[open_paren..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close_paren = Some(open_paren + idx);
                    break;
                }
            }
            _ => {}
        }
    }
    let tail = &after_kw[close_paren? + 1..];
    let (body_start, body_end) = find_body_brace_span(tail)?;
    Some(tail[body_start + 1..body_end].trim())
}

fn find_body_brace_span(tail: &str) -> Option<(usize, usize)> {
    let bytes = tail.as_bytes();
    let mut blocks = Vec::new();
    let mut idx = 0usize;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut angle_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut current_open = None;

    while idx < bytes.len() {
        let rest = &bytes[idx..];
        if brace_depth == 0 && (rest.starts_with(b"->") || rest.starts_with(b"=>")) {
            idx += 2;
            continue;
        }
        match bytes[idx] {
            b'{' => {
                if brace_depth == 0 && paren_depth == 0 && bracket_depth == 0 && angle_depth == 0 {
                    current_open = Some(idx);
                }
                brace_depth += 1;
            }
            b'}' if brace_depth > 0 => {
                brace_depth -= 1;
                if brace_depth == 0
                    && let Some(open) = current_open.take()
                {
                    blocks.push((open, idx));
                }
            }
            b'(' if brace_depth == 0 => paren_depth += 1,
            b')' if brace_depth == 0 => paren_depth = paren_depth.saturating_sub(1),
            b'[' if brace_depth == 0 => bracket_depth += 1,
            b']' if brace_depth == 0 => bracket_depth = bracket_depth.saturating_sub(1),
            b'<' if brace_depth == 0 && paren_depth == 0 && bracket_depth == 0 => angle_depth += 1,
            b'>' if brace_depth == 0 && paren_depth == 0 && bracket_depth == 0 => {
                angle_depth = angle_depth.saturating_sub(1);
            }
            _ => {}
        }
        idx += 1;
    }

    let &(open, close) = blocks.last()?;
    if blocks.len() == 1
        && tail.trim_start().starts_with(':')
        && tail[..open].trim() == ":"
        && matches!(tail[close + 1..].trim(), "" | ";")
    {
        return None;
    }
    Some((open, close))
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
