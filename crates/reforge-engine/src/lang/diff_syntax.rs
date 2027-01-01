//! Language syntax classifiers for sanitized diff lines (branch/function openers,
//! surface ratchets, and test-skip directives), owned by `lang/` and exposed to CLI
//! guards through `api::syntax`.

use std::collections::BTreeSet;
use std::path::Path;

const MAX_MULTILINE_SKIP_WINDOW: usize = 5;

const FALLBACK_KEYWORDS: &[&str] = &["legacy", "compat", "fallback"];

const NON_CODE_EXTENSIONS: &[&str] = &[
    "md", "markdown", "txt", "rst", "json", "toml", "yaml", "yml", "lock", "csv", "svg", "html",
    "css", "xml", "ini", "cfg",
];

const DIRECT_CLI_FLAG_MARKERS: &[&str] = &[
    "Arg::new(",
    "@click.option(",
    "typer.Option(",
    "flag.Var(",
    ".StringP(",
    ".StringVarP(",
    ".BoolP(",
    ".BoolVarP(",
    ".IntP(",
    ".IntVarP(",
];

const GO_FLAG_TYPES: &[&str] = &[
    "String", "Bool", "Int", "Int64", "Uint", "Uint64", "Float64", "Duration",
];
const COBRA_FLAG_TYPES: &[&str] = &[
    "String", "Bool", "Int", "Uint", "Float", "Duration", "Count",
];
const OPTION_CALL_FLAG_MARKERS: &[&str] = &["\"--", "'--", "describe:", "demandOption"];

const ENV_VAR_PATTERNS: &[&str] = &[
    "os.getenv(",
    "os.environ",
    "process.env.",
    "process.env[",
    "std::env::var(",
    "env::var(",
    "std::env::var_os(",
    "env::var_os(",
    "os.Getenv(",
    "os.LookupEnv(",
    "System.getenv(",
    "Environment.GetEnvironmentVariable(",
];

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

fn contains_marker_matching(
    haystack: &str,
    marker: &str,
    matches_boundaries: impl Fn(usize, usize) -> bool,
) -> bool {
    haystack
        .match_indices(marker)
        .any(|(start, _)| matches_boundaries(start, start + marker.len()))
}

/// Match Jasmine/Jest focused `fit(` only at statement boundaries (start of line or
/// after `;` / `{` / `}`), avoiding false positives on `mod::fit(x)`, `model.fit(x)`,
/// `fn fit(...)`, `def fit(...)`, `let y = fit(x)`, etc.
fn contains_statement_start_fit(haystack: &str) -> bool {
    contains_marker_matching(haystack, "fit(", |start, _| {
        let prev_non_ws = haystack[..start].trim_end().chars().next_back();
        matches!(prev_non_ws, None | Some(';' | '{' | '}'))
    })
}

fn contains_ident_start_marker(haystack: &str, marker: &str) -> bool {
    contains_marker_matching(haystack, marker, |start, _| {
        let prev_char = haystack[..start].chars().next_back();
        !prev_char.is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | ':'))
    })
}

fn contains_word_boundary_marker(haystack: &str, marker: &str) -> bool {
    contains_marker_matching(haystack, marker, |_, end| {
        let next_char = haystack[end..].chars().next();
        !next_char.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    })
}

pub fn is_non_code_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| NON_CODE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

pub fn is_env_var_read(trimmed: &str) -> bool {
    ENV_VAR_PATTERNS.iter().any(|pat| trimmed.contains(pat))
}

pub fn matches_surface_branch_keyword(trimmed: &str) -> bool {
    is_branch_or_fn_opener(trimmed) && contains_identifier_word(trimmed, FALLBACK_KEYWORDS)
}

pub(crate) fn find_matching_paren(text: &str, open_paren_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, &b) in text.as_bytes()[open_paren_idx..].iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open_paren_idx + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn balanced_paren_end(text: &str, open_paren_idx: usize) -> usize {
    find_matching_paren(text, open_paren_idx).unwrap_or(text.len())
}

fn line_at_offset(start_line: usize, chunk: &str, offset: usize) -> usize {
    start_line + chunk[..offset].bytes().filter(|&b| b == b'\n').count()
}

fn clap_arg_top_level_keys(body: &str) -> Vec<&str> {
    fn leading_key(seg: &str) -> Option<&str> {
        let key = leading_ident(seg.trim_start());
        (!key.is_empty()).then_some(key)
    }
    let (mut keys, mut depth, mut seg_start) = (Vec::new(), 0usize, 0usize);
    for (idx, b) in body.bytes().enumerate() {
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                if let Some(key) = leading_key(&body[seg_start..idx]) {
                    keys.push(key);
                }
                seg_start = idx + 1;
            }
            _ => {}
        }
    }
    if let Some(key) = leading_key(&body[seg_start..]) {
        keys.push(key);
    }
    keys
}

fn for_each_occurrence(haystack: &str, needle: &str, mut f: impl FnMut(usize)) {
    for (pos, _) in haystack.match_indices(needle) {
        f(pos);
    }
}

pub fn find_cli_flag_lines_in_chunk(
    start_line: usize,
    code_only: &str,
    no_comments: &str,
    file_has_yargs: bool,
    out_lines: &mut BTreeSet<usize>,
) {
    let mut search = 0;
    while let Some(rel) = code_only[search..].find("#[arg(") {
        let pos = search + rel;
        let open_idx = pos + "#[arg".len();
        let close_idx = balanced_paren_end(code_only, open_idx);
        let keys = clap_arg_top_level_keys(&code_only[open_idx + 1..close_idx]);
        if !keys.contains(&"skip") && (keys.contains(&"long") || keys.contains(&"short")) {
            out_lines.insert(line_at_offset(start_line, code_only, pos));
        }
        search = close_idx.min(code_only.len()).max(pos + 1);
    }

    for marker in DIRECT_CLI_FLAG_MARKERS {
        for_each_occurrence(code_only, marker, |pos| {
            out_lines.insert(line_at_offset(start_line, code_only, pos));
        });
    }
    for_each_occurrence(code_only, "flag.", |pos| {
        let rest = &code_only[pos + 5..];
        if GO_FLAG_TYPES.iter().any(|t| {
            rest.strip_prefix(t)
                .is_some_and(|after| after.starts_with('(') || after.starts_with("Var("))
        }) {
            out_lines.insert(line_at_offset(start_line, code_only, pos));
        }
    });
    for prefix in [".Flags().", ".PersistentFlags()."] {
        for_each_occurrence(code_only, prefix, |pos| {
            let rest = &code_only[pos + prefix.len()..];
            if COBRA_FLAG_TYPES.iter().any(|t| rest.starts_with(t)) {
                out_lines.insert(line_at_offset(start_line, code_only, pos));
            }
        });
    }

    let has_yargs = file_has_yargs || code_only.contains("yargs");
    for call_marker in [".option(", ".options(", "add_argument("] {
        for_each_occurrence(code_only, call_marker, |pos| {
            let open_idx = pos + call_marker.len() - 1;
            let close_idx = balanced_paren_end(code_only, open_idx);
            let code_body = &code_only[open_idx + 1..close_idx];
            let raw_body = no_comments
                .get(open_idx + 1..close_idx)
                .unwrap_or(code_body);
            let is_flag = match call_marker {
                ".options(" => has_yargs,
                ".option(" => {
                    has_yargs
                        || OPTION_CALL_FLAG_MARKERS
                            .iter()
                            .any(|m| raw_body.contains(m))
                        || contains_identifier_word(code_body, &["long"])
                }
                "add_argument(" => {
                    ["\"--", "'--"].iter().any(|m| raw_body.contains(m))
                        || contains_identifier_word(code_body, &["long"])
                }
                _ => false,
            };
            if is_flag {
                out_lines.insert(line_at_offset(start_line, code_only, pos));
            }
        });
    }
}

fn contains_identifier_word(text: &str, targets: &[&str]) -> bool {
    let bytes = text.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        if !bytes[start].is_ascii_alphanumeric() {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
            let (prev, curr) = (bytes[end - 1], bytes[end]);
            let boundary = (prev.is_ascii_lowercase() && curr.is_ascii_uppercase())
                || (prev.is_ascii_uppercase()
                    && curr.is_ascii_uppercase()
                    && bytes.get(end + 1).is_some_and(u8::is_ascii_lowercase));
            if boundary {
                break;
            }
            end += 1;
        }
        let word = text[start..end].to_ascii_lowercase();
        let trimmed = word.trim_end_matches(|c: char| c.is_ascii_digit());
        if targets.iter().any(|t| word == *t || trimmed == *t) {
            return true;
        }
        start = end;
    }
    false
}

/// Detect single-line and multi-line test-skip directives across sorted `(line_no, sanitized_text)` entries.
pub(crate) fn find_test_skip_lines_in_sanitized(
    sanitized: &[(usize, String)],
    allow_js_fit: bool,
) -> BTreeSet<usize> {
    let mut reported = BTreeSet::new();
    for (line_no, text) in sanitized {
        let trimmed = text.trim();
        if !trimmed.is_empty() && is_test_skip_directive_with_js_fit(trimmed, allow_js_fit) {
            reported.insert(*line_no);
        }
    }

    let mut run_start = 0;
    while run_start < sanitized.len() {
        let mut run_end = run_start + 1;
        while run_end < sanitized.len() && sanitized[run_end].0 == sanitized[run_end - 1].0 + 1 {
            run_end += 1;
        }
        let lines = &sanitized[run_start..run_end];
        let mut idx = 0;
        while idx + 1 < lines.len() {
            if reported.contains(&lines[idx].0) {
                idx += 1;
                continue;
            }
            let max_len = MAX_MULTILINE_SKIP_WINDOW.min(lines.len() - idx);
            let mut matched_end = None;
            for len in 2..=max_len {
                let end = idx + len;
                if reported.contains(&lines[end - 1].0) {
                    break;
                }
                if matches_multiline_skip(&lines[idx..end], allow_js_fit) {
                    let mut start = idx;
                    while start + 1 < end
                        && matches_multiline_skip(&lines[start + 1..end], allow_js_fit)
                    {
                        start += 1;
                    }
                    reported.insert(lines[start].0);
                    matched_end = Some(end);
                    break;
                }
            }
            idx = matched_end.unwrap_or(idx + 1);
        }
        run_start = run_end;
    }
    reported
}

fn matches_multiline_skip(slice: &[(usize, String)], allow_js_fit: bool) -> bool {
    let mut joined = String::new();
    for (_, text) in slice {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !joined.is_empty()
            && !trimmed.starts_with('.')
            && !joined.ends_with('.')
            && !trimmed.starts_with("::")
            && !joined.ends_with("::")
        {
            joined.push(' ');
        }
        joined.push_str(trimmed);
    }
    !joined.is_empty() && is_test_skip_directive_with_js_fit(&joined, allow_js_fit)
}

/// Remove common leading indentation from a diff hunk snippet (used for Python).
pub(crate) fn dedent_snippet(snippet: &str) -> String {
    let min_indent = snippet
        .split('\n')
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            line.bytes()
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count()
        })
        .min()
        .unwrap_or(0);
    if min_indent == 0 {
        return snippet.to_string();
    }
    snippet
        .split('\n')
        .map(|line| {
            let trim = line
                .bytes()
                .take(min_indent)
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count();
            &line[trim..]
        })
        .collect::<Vec<_>>()
        .join("\n")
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
