use crate::lang::terminal_callee_name;

pub(super) fn import_matches(stmt: &str, forbidden: &str) -> bool {
    let normalized = forbidden
        .trim_matches('*')
        .trim_matches('/')
        .to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    let stmt_lower = stmt.to_ascii_lowercase();
    let dotted = normalized.replace('/', ".");
    let rust_path = normalized.replace('/', "::");
    contains_bounded_token(&stmt_lower, &normalized)
        || contains_bounded_token(&stmt_lower, &dotted)
        || contains_bounded_token(&stmt_lower, &rust_path)
}

fn contains_bounded_token(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    haystack.match_indices(needle).any(|(idx, _)| {
        let before_ok = idx == 0 || {
            let before = bytes[idx - 1];
            !(before.is_ascii_alphanumeric() || before == b'_')
        };
        let after_idx = idx + needle.len();
        let after_ok = after_idx >= bytes.len() || {
            let after = bytes[after_idx];
            !(after.is_ascii_alphanumeric() || after == b'_')
        };
        before_ok && after_ok
    })
}

pub(super) fn call_matches(callee_text: &str, forbidden: &str) -> bool {
    let trimmed = forbidden.trim();
    if trimmed.is_empty() {
        return false;
    }
    let normalized = callee_text
        .split("::<")
        .next()
        .unwrap_or(callee_text)
        .split('<')
        .next()
        .unwrap_or(callee_text)
        .trim();
    if normalized == trimmed {
        return true;
    }
    if normalized.strip_suffix(trimmed).is_some_and(|prefix| {
        prefix.ends_with("::") || prefix.ends_with('.') || prefix.ends_with("->")
    }) {
        return true;
    }
    !trimmed.contains([':', '.']) && terminal_callee_name(normalized) == trimmed
}
