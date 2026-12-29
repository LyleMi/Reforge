use crate::lang::{strip_generic_args, terminal_callee_name};

pub(super) fn import_matches(stmt: &str, forbidden: &str) -> bool {
    let normalized = forbidden
        .trim()
        .trim_matches('*')
        .trim_matches('/')
        .trim_end_matches("::")
        .trim_end_matches('.')
        .trim_matches('/')
        .to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    let stmt_lower = stmt.to_ascii_lowercase();
    let dotted = normalized.replace('/', ".").replace("::", ".");
    let rust_path = normalized.replace('/', "::").replace('.', "::");
    let slash_path = normalized.replace("::", "/").replace('.', "/");
    contains_bounded_token(&stmt_lower, &normalized)
        || contains_bounded_token(&stmt_lower, &dotted)
        || contains_bounded_token(&stmt_lower, &rust_path)
        || contains_bounded_token(&stmt_lower, &slash_path)
}

fn contains_bounded_token(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    haystack.match_indices(needle).any(|(idx, _)| {
        let before_ok = idx == 0 || {
            let before = bytes[idx - 1];
            !(before.is_ascii_alphanumeric() || matches!(before, b'_' | b'-'))
        };
        let after_idx = idx + needle.len();
        let after_ok = after_idx >= bytes.len() || {
            let after = bytes[after_idx];
            !(after.is_ascii_alphanumeric() || matches!(after, b'_' | b'-'))
        };
        before_ok && after_ok
    })
}

pub(super) fn call_matches(callee_text: &str, forbidden: &str) -> bool {
    let trimmed = forbidden.trim();
    if trimmed.is_empty() {
        return false;
    }
    let normalized = strip_generic_args(callee_text);
    let normalized = normalized.trim();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_matches_handles_boundaries_wildcards_and_separators() {
        assert!(!import_matches("import x from './my-skills';", "skills"));
        assert!(import_matches("import x from './skills/foo';", "skills"));
        assert!(import_matches("use foo::bar;", "foo::*"));
        assert!(import_matches("import foo.bar;", "foo.*"));
        assert!(!import_matches("use foo_bar::baz;", "foo::*"));
        assert!(import_matches("MyPkg.Ui", "MyPkg/Ui"));
        assert!(import_matches("MyPkg.Ui", "MyPkg.Ui"));
        assert!(import_matches("crate::api; crate::scan", "crate::api"));
    }

    #[test]
    fn call_matches_handles_turbofish_comparisons_and_ufcs() {
        assert!(call_matches("Vec::<u8>::new", "Vec::new"));
        assert!(call_matches(
            "std::vec::Vec::<Result<i32, Box<dyn Fn() -> i32>>>::new",
            "Vec::new"
        ));
        assert!(call_matches("toml::from_str::<Config>", "toml::from_str"));
        assert!(call_matches("(x < 1 ? a : b).banned_call", "banned_call"));
        assert!(call_matches("(if a < b { &x } else { &y }).banned_call", "banned_call"));
        assert!(call_matches("(x if a < b else y).banned_call", "banned_call"));
        assert!(call_matches("<T as MyTrait>::banned_call", "MyTrait::banned_call"));
        assert!(call_matches("<T as MyTrait<u8>>::banned_call", "MyTrait::banned_call"));
    }
}
