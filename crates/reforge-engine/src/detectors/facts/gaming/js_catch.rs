use crate::lang::LanguageFamily;

use super::multi_lang::is_substantive_comment;

pub(super) fn detect_js_silent_swallow(lines: &[&str], index: usize) -> Option<String> {
    let trimmed = lines[index].trim();
    if trimmed.starts_with(['/', '*']) {
        return None;
    }
    let family = Some(LanguageFamily::JavaScriptTypeScript);
    let code =
        crate::detectors::facts::strip_code_line_literals_and_comments_for_family(trimmed, family);
    let after_catch = extract_js_catch_clause_tail(&code)?;
    let brace_offset = after_catch.find('{')?;
    let tail_start = code.len() - after_catch.len();
    let raw_brace_offset = tail_start + brace_offset;
    let body = collect_catch_body(lines, index, trimmed.get(raw_brace_offset + 1..)?)?;
    classify_catch_body(&body)
}

fn collect_catch_body(lines: &[&str], index: usize, first_tail: &str) -> Option<String> {
    let mut body = String::new();
    let mut depth: usize = 1;
    for chunk in std::iter::once(first_tail).chain(lines[index + 1..].iter().take(19).copied()) {
        if append_chunk_until_close(chunk, &mut depth, &mut body) {
            return Some(body);
        }
        body.push('\n');
    }
    None
}

fn append_chunk_until_close(chunk: &str, depth: &mut usize, body: &mut String) -> bool {
    for ch in chunk.chars() {
        if ch == '{' {
            *depth += 1;
            body.push(ch);
            continue;
        }
        if ch == '}' {
            *depth = depth.saturating_sub(1);
            if *depth == 0 {
                return true;
            }
        }
        body.push(ch);
    }
    false
}

fn classify_catch_body(raw_body: &str) -> Option<String> {
    let mut statements = Vec::new();
    for line in raw_body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(stmt) = extract_catch_statement(trimmed)? {
            statements.push(stmt);
        }
    }
    if statements.is_empty() {
        return Some(
            "empty catch block silently swallows errors without handling or substantive comment"
                .to_string(),
        );
    }
    if statements.len() == 1 && is_noop_js_statement(&statements[0]) {
        return Some(format!(
            "catch block silently discards error with no-op `{}`",
            statements[0]
        ));
    }
    None
}

/// Returns `None` when the line provides a substantive explanatory comment,
/// `Some(None)` when the line is only a vacuous comment, or `Some(Some(stmt))` for code.
fn extract_catch_statement(trimmed: &str) -> Option<Option<String>> {
    if is_comment_only_js_line(trimmed) {
        return (!is_substantive_comment(trimmed)).then_some(None);
    }
    let code = crate::detectors::facts::strip_code_line_literals_and_comments_for_family(
        trimmed,
        Some(LanguageFamily::JavaScriptTypeScript),
    );
    let cleaned = code.trim();
    if cleaned.is_empty() {
        return (!is_substantive_comment(trimmed)).then_some(None);
    }
    Some(Some(cleaned.to_string()))
}

fn is_comment_only_js_line(trimmed: &str) -> bool {
    trimmed.starts_with("//")
        || (trimmed.starts_with("/*") && trimmed.ends_with("*/"))
        || trimmed.starts_with('*')
}

fn is_noop_js_statement(stmt: &str) -> bool {
    let normalized = stmt.trim().trim_end_matches(';').trim();
    normalized.starts_with("void ") || normalized == "undefined"
}

fn extract_js_catch_clause_tail(code: &str) -> Option<&str> {
    for (idx, _) in code.match_indices("catch") {
        let before = idx
            .checked_sub(1)
            .and_then(|i| code.as_bytes().get(i))
            .copied();
        let after = code.as_bytes().get(idx + 5).copied();
        // Reject `.catch(...)` promise methods and identifiers like `catchAll`.
        let valid_before = before.is_none_or(|b| b == b'}' || b.is_ascii_whitespace());
        let valid_after = after.is_some_and(|b| b == b'(' || b == b'{' || b.is_ascii_whitespace());
        if valid_before && valid_after {
            return Some(&code[idx + 5..]);
        }
    }
    None
}
