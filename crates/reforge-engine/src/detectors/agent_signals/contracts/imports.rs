use crate::lang::{strip_generic_args, terminal_callee_name};

pub(super) struct CompiledImportPattern<'a> {
    pub(super) raw: &'a str,
    normalized: String,
    dotted: String,
    rust_path: String,
    slash_path: String,
}

impl<'a> CompiledImportPattern<'a> {
    pub(super) fn compile(forbidden: &'a str) -> Option<Self> {
        let normalized = normalize_import_pattern(forbidden);
        if normalized.is_empty() {
            return None;
        }
        let dotted = normalized.replace('/', ".").replace("::", ".");
        let rust_path = normalized.replace(['/', '.'], "::");
        let slash_path = normalized.replace("::", "/").replace('.', "/");
        Some(Self {
            raw: forbidden,
            normalized,
            dotted,
            rust_path,
            slash_path,
        })
    }

    pub(super) fn matches_lower(&self, stmt_lower: &str) -> bool {
        contains_bounded_token(stmt_lower, &self.normalized)
            || contains_bounded_token(stmt_lower, &self.dotted)
            || contains_bounded_token(stmt_lower, &self.rust_path)
            || contains_bounded_token(stmt_lower, &self.slash_path)
    }
}

pub(super) struct CompiledCallPattern<'a> {
    pub(super) raw: &'a str,
    compacted: String,
    is_bare_terminal: bool,
}

impl<'a> CompiledCallPattern<'a> {
    pub(super) fn compile(forbidden: &'a str) -> Option<Self> {
        let compacted = compact_call_path(forbidden.trim().trim_end_matches('!'));
        if compacted.is_empty() {
            return None;
        }
        let is_bare_terminal = !compacted.contains([':', '.']);
        Some(Self {
            raw: forbidden,
            compacted,
            is_bare_terminal,
        })
    }

    pub(super) fn matches_normalized(&self, normalized_callee: &str) -> bool {
        if normalized_callee == self.compacted {
            return true;
        }
        if normalized_callee
            .strip_suffix(self.compacted.as_str())
            .is_some_and(|prefix| {
                prefix.ends_with("::") || prefix.ends_with('.') || prefix.ends_with("->")
            })
        {
            return true;
        }
        self.is_bare_terminal && terminal_callee_name(normalized_callee) == self.compacted
    }
}

pub(super) fn normalize_observed_call(callee_text: &str) -> String {
    let compacted = compact_call_path(callee_text.trim().trim_end_matches('!'));
    let stripped = strip_generic_args(&compacted);
    if stripped == compacted {
        compacted
    } else {
        compact_call_path(&stripped)
    }
}

fn normalize_import_pattern(forbidden: &str) -> String {
    let mut s = forbidden.trim();
    loop {
        let next = s
            .trim_start_matches("./")
            .trim_start_matches("::")
            .trim_start_matches('/')
            .trim_start_matches('*')
            .trim_end_matches("::")
            .trim_end_matches('/')
            .trim_end_matches('*')
            .trim_end_matches('.');
        if next.len() == s.len() {
            break;
        }
        s = next;
    }
    s.to_ascii_lowercase()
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

fn compact_call_path(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_ws = false;
    let trimmed = text.trim();
    let bytes = trimmed.as_bytes();
    let mut idx = 0;
    while idx < bytes.len() {
        let ch = trimmed[idx..].chars().next().unwrap();
        if ch.is_whitespace() {
            pending_ws = !out.is_empty();
            idx += ch.len_utf8();
            continue;
        }
        let sep_len = if trimmed[idx..].starts_with("::") || trimmed[idx..].starts_with("->") {
            2
        } else if ch == '.' {
            1
        } else {
            0
        };
        if sep_len > 0 {
            out.push_str(&trimmed[idx..idx + sep_len]);
            pending_ws = false;
            idx += sep_len;
            continue;
        }
        if pending_ws && !(out.ends_with("::") || out.ends_with('.') || out.ends_with("->")) {
            out.push(' ');
        }
        pending_ws = false;
        out.push(ch);
        idx += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn import_matches(stmt: &str, forbidden: &str) -> bool {
        CompiledImportPattern::compile(forbidden)
            .is_some_and(|p| p.matches_lower(&stmt.to_ascii_lowercase()))
    }

    fn call_matches(callee_text: &str, forbidden: &str) -> bool {
        CompiledCallPattern::compile(forbidden)
            .is_some_and(|p| p.matches_normalized(&normalize_observed_call(callee_text)))
    }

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
        assert!(import_matches("import x from '../foo/bar';", "./foo"));
        assert!(import_matches("use foo::bar;", "::foo::*"));
        assert!(import_matches("import x from './foo/bar';", "foo/*/"));
        assert!(!import_matches("use foo::bar;", "./"));
    }

    #[test]
    fn call_matches_handles_turbofish_comparisons_and_ufcs() {
        assert!(call_matches("println", "println!"));
        assert!(call_matches("std::println", "std::println!"));
        assert!(call_matches("std::println", "println!"));
        assert!(call_matches("Vec::<u8>::new", "Vec::new"));
        assert!(call_matches(
            "std::vec::Vec::<Result<i32, Box<dyn Fn() -> i32>>>::new",
            "Vec::new"
        ));
        assert!(call_matches("toml::from_str::<Config>", "toml::from_str"));
        assert!(call_matches("(x < 1 ? a : b).banned_call", "banned_call"));
        assert!(call_matches(
            "(if a < b { &x } else { &y }).banned_call",
            "banned_call"
        ));
        assert!(call_matches(
            "(x if a < b else y).banned_call",
            "banned_call"
        ));
        assert!(call_matches(
            "<T as MyTrait>::banned_call",
            "MyTrait::banned_call"
        ));
        assert!(call_matches(
            "<T as MyTrait<u8>>::banned_call",
            "MyTrait::banned_call"
        ));
        assert!(call_matches(
            "crate::api\n    ::banned_call",
            "crate::api::banned_call"
        ));
        assert!(call_matches(
            "crate :: api\n :: banned_call",
            "api::banned_call"
        ));
        assert!(call_matches("obj\n  .banned_call", "obj.banned_call"));
        assert!(call_matches("Vec\n  ::<u8>\n  ::new", "Vec::new"));
    }
}
