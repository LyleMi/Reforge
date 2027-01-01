//! Language syntax classifiers for sanitized diff lines (branch/function openers and
//! test-skip directives), owned by `lang/` and exposed to CLI guards through `api::syntax`.

const BRANCH_MODIFIERS: &[&str] = &[
    "pub",
    "export",
    "default",
    "async",
    "unsafe",
    "const",
    "static",
    "private",
    "public",
    "protected",
];

const IDENT_START_SKIP_MARKERS: &[&str] = &[
    "test.skip(",
    "it.skip(",
    "describe.skip(",
    "test.todo(",
    "it.todo(",
    "test.only(",
    "it.only(",
    "xit(",
    "xdescribe(",
    "pytest.skip(",
    "t.Skip(",
    "t.Skipf(",
    "t.SkipNow(",
];

const WORD_BOUNDARY_SKIP_MARKERS: &[&str] = &[
    "#[ignore",
    "@pytest.mark.skip",
    "@unittest.skip",
    "@Disabled",
    "@Ignore",
];

/// Classify whether a comment-stripped source line opens a control-flow branch or
/// function declaration (case-insensitive, zero allocations).
pub(crate) fn is_branch_or_fn_opener(line: &str) -> bool {
    let head = strip_branch_modifiers(line);
    matches_branch_or_fn_head(head)
}

fn matches_branch_or_fn_head(head: &str) -> bool {
    let word = leading_ident(head);
    let after = &head[word.len()..];
    if word.eq_ignore_ascii_case("else")
        && let Some(rest) = after.strip_prefix(|ch: char| ch.is_ascii_whitespace())
    {
        return matches_branch_or_fn_head(rest.trim_start());
    }
    if word.eq_ignore_ascii_case("if") {
        return after.starts_with('(') || after.starts_with(|ch: char| ch.is_ascii_whitespace());
    }
    if word.eq_ignore_ascii_case("elif")
        || word.eq_ignore_ascii_case("def")
        || word.eq_ignore_ascii_case("fn")
        || word.eq_ignore_ascii_case("function")
        || word.eq_ignore_ascii_case("func")
    {
        return after.starts_with(|ch: char| ch.is_ascii_whitespace());
    }
    false
}

fn strip_branch_modifiers(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix('}') {
            s = rest;
            continue;
        }
        let word = leading_ident(s);
        let after = &s[word.len()..];
        if word.eq_ignore_ascii_case("pub")
            && let Some(rest) = after.strip_prefix('(')
            && let Some((_, tail)) = rest.split_once(')')
        {
            s = tail;
            continue;
        }
        let is_modifier = BRANCH_MODIFIERS
            .iter()
            .any(|modifier| word.eq_ignore_ascii_case(modifier))
            && after.starts_with(|ch: char| ch.is_ascii_whitespace());
        if !is_modifier {
            return s;
        }
        s = after;
    }
}

fn leading_ident(s: &str) -> &str {
    let end = s
        .find(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .unwrap_or(s.len());
    &s[..end]
}

/// Language-aware classifier for test-skip or ignore directives that restricts Jasmine/Jest
/// `fit(` focused-test matching to JS/TS files.
pub(crate) fn is_test_skip_directive_with_js_fit(sanitized: &str, allow_js_fit: bool) -> bool {
    if IDENT_START_SKIP_MARKERS
        .iter()
        .any(|marker| contains_ident_start_marker(sanitized, marker))
        || (allow_js_fit && contains_statement_start_fit(sanitized))
        || WORD_BOUNDARY_SKIP_MARKERS
            .iter()
            .any(|marker| contains_word_boundary_marker(sanitized, marker))
    {
        return true;
    }
    let compact: String = sanitized.chars().filter(|c| !c.is_whitespace()).collect();
    contains_word_boundary_marker(&compact, "#[ignore")
        || compact.contains("[Fact(Skip=")
        || compact.contains("[Theory(Skip=")
        || compact.contains("#[cfg(any())]")
        || compact.contains("#[cfg(false)]")
}

/// Match Jasmine/Jest focused `fit(` only at statement boundaries (start of line or
/// after `;` / `{` / `}`), avoiding false positives on `mod::fit(x)`, `model.fit(x)`,
/// `fn fit(...)`, `def fit(...)`, `let y = fit(x)`, etc.
fn contains_statement_start_fit(haystack: &str) -> bool {
    let mut search_from = 0;
    while let Some(offset) = haystack[search_from..].find("fit(") {
        let start = search_from + offset;
        let prev_non_ws = haystack[..start].trim_end().chars().next_back();
        if matches!(prev_non_ws, None | Some(';' | '{' | '}')) {
            return true;
        }
        search_from = start + "fit(".len();
    }
    false
}

fn contains_ident_start_marker(haystack: &str, marker: &str) -> bool {
    let mut search_from = 0;
    while let Some(offset) = haystack[search_from..].find(marker) {
        let start = search_from + offset;
        let prev_char = haystack[..start].chars().next_back();
        if !prev_char.is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | ':'))
        {
            return true;
        }
        search_from = start + marker.len();
    }
    false
}

fn contains_word_boundary_marker(haystack: &str, marker: &str) -> bool {
    let mut search_from = 0;
    while let Some(offset) = haystack[search_from..].find(marker) {
        let end = search_from + offset + marker.len();
        let next_char = haystack[end..].chars().next();
        if !next_char.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
            return true;
        }
        search_from = end;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_branch_openers_and_test_skip_directives() {
        for opener in [
            "pub(crate) async fn handle_fallback() {}",
            "async def load_fallback():",
            "export function runLegacy() {}",
            "} else if use_compat {",
            "IF (compat) {",
        ] {
            assert!(is_branch_or_fn_opener(opener), "{opener}");
        }
        for non_opener in ["let compat = true;", "if_enabled();"] {
            assert!(!is_branch_or_fn_opener(non_opener), "{non_opener}");
        }
        for (line, expected) in [
            ("#[ ignore ]", true),
            ("#[ignore_warnings]", false),
            ("@pytest.mark.skip(reason='flaky')", true),
            ("@pytest.mark.skipif(cond)", false),
            ("[Fact(Skip = )]", true),
            ("#[cfg(any())]", true),
            ("std::process::exit(1);", false),
            ("audit.skip(n);", false),
            ("xit(\"skipped\", () => {})", true),
            ("t.Skipf(\"flaky: %s\", reason)", true),
            (
                "describe(\"s\", () => { fit(\"focused\", () => {}); })",
                true,
            ),
            ("model.fit(x);", false),
            ("let y = fit(x);", false),
        ] {
            assert_eq!(
                is_test_skip_directive_with_js_fit(line, true),
                expected,
                "{line}"
            );
        }
        assert!(!is_test_skip_directive_with_js_fit("fit(x);", false));
    }
}
