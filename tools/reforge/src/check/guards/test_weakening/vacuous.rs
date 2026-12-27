const TRUE_ASSERT_CALLEES: &[&str] = &[
    "asserttrue",
    "assert_true",
    "assert.true",
    "assert.istrue",
    "require.true",
];

const FALSE_ASSERT_CALLEES: &[&str] = &[
    "assertfalse",
    "assert_false",
    "assert.false",
    "assert.isfalse",
    "require.false",
];

const EQUAL_ASSERT_CALLEES: &[&str] = &[
    "assertequal",
    "assertequals",
    "assert_equal",
    "assert.equal",
    "assert.strictequal",
    "assert.deepequal",
    "assert.deepstrictequal",
    "require.equal",
];

#[derive(Default)]
struct QuoteScanner {
    quote: Option<char>,
    escaped: bool,
}

impl QuoteScanner {
    /// Advances past `ch`. Returns `true` when `ch` is inside or terminates a quoted literal.
    fn step(&mut self, ch: char) -> bool {
        if self.escaped {
            self.escaped = false;
            return true;
        }
        if let Some(active) = self.quote {
            if ch == '\\' {
                self.escaped = true;
            } else if ch == active {
                self.quote = None;
            }
            return true;
        }
        if matches!(ch, '"' | '\'' | '`') {
            self.quote = Some(ch);
            return true;
        }
        false
    }
}

pub(super) fn is_vacuous_assertion(trimmed: &str) -> bool {
    let code = strip_trailing_comment(trimmed).trim();
    if code.is_empty() {
        return false;
    }
    split_top_level_statements(code)
        .into_iter()
        .any(is_vacuous_statement)
}

fn is_vacuous_statement(stmt: &str) -> bool {
    let code = stmt.trim().trim_end_matches(';').trim();
    if code.is_empty() {
        return false;
    }
    if is_vacuous_rust_macro(code)
        || is_vacuous_python_assert(code)
        || is_vacuous_expect_chain(code)
        || is_vacuous_call_assertion(code)
    {
        return true;
    }
    if let Some((_, after_colon)) = code.split_once(':') {
        let tail = after_colon.trim();
        if tail.starts_with("assert") && is_vacuous_python_assert(tail) {
            return true;
        }
    }
    false
}

fn split_top_level_statements(code: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start: usize = 0;
    let mut paren_depth: usize = 0;
    let mut quotes = QuoteScanner::default();
    for (idx, ch) in code.char_indices() {
        if quotes.step(ch) {
            continue;
        }
        match ch {
            '(' | '[' => paren_depth += 1,
            ')' | ']' => paren_depth = paren_depth.saturating_sub(1),
            ';' | '{' | '}' if paren_depth == 0 => {
                push_non_empty(&mut parts, &code[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    push_non_empty(&mut parts, &code[start..]);
    parts
}

fn push_non_empty<'a>(parts: &mut Vec<&'a str>, slice: &'a str) {
    let trimmed = slice.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed);
    }
}

fn strip_trailing_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut quotes = QuoteScanner::default();
    for (idx, ch) in line.char_indices() {
        if quotes.step(ch) {
            continue;
        }
        let next = bytes.get(idx + 1).copied();
        if (ch == '/' && next == Some(b'/'))
            || (ch == '#' && next != Some(b'[') && next != Some(b'!'))
        {
            return &line[..idx];
        }
    }
    line
}

fn is_vacuous_rust_macro(code: &str) -> bool {
    for prefix in ["assert!", "debug_assert!"] {
        if let Some(inner) = strip_macro_args(code, prefix) {
            let args = split_top_level_args(inner);
            return args.first().is_some_and(|expr| is_tautological_bool(expr));
        }
    }
    for prefix in ["assert_eq!", "debug_assert_eq!"] {
        if let Some(inner) = strip_macro_args(code, prefix) {
            let args = split_top_level_args(inner);
            return args.len() >= 2 && same_constant_literal(args[0], args[1]);
        }
    }
    false
}

fn strip_macro_args<'a>(code: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = code.strip_prefix(prefix)?.trim();
    strip_balanced_delimiters(rest, '(', ')')
        .or_else(|| strip_balanced_delimiters(rest, '[', ']'))
}

fn is_vacuous_python_assert(code: &str) -> bool {
    let Some(rest) = code.strip_prefix("assert") else {
        return false;
    };
    if !rest.starts_with(char::is_whitespace) && !rest.starts_with('(') {
        return false;
    }
    let expr = rest.trim();
    let args = split_top_level_args(expr);
    let cond = args.first().copied().unwrap_or(expr);
    is_tautological_bool(cond)
}

fn is_vacuous_expect_chain(code: &str) -> bool {
    let Some(rest) = code.strip_prefix("expect") else {
        return false;
    };
    let Some((lhs, tail)) = take_balanced_group(rest.trim_start(), '(', ')') else {
        return false;
    };
    let Some(chain) = tail.trim_start().strip_prefix('.') else {
        return false;
    };
    let Some(open) = chain.find('(') else {
        return false;
    };
    let matcher = chain[..open].trim().to_ascii_lowercase();
    let Some(rhs) = strip_balanced_delimiters(chain[open..].trim(), '(', ')') else {
        return false;
    };
    match matcher.as_str() {
        "tobe" | "toequal" | "tostrictequal" | "toeq" => {
            same_constant_literal(lhs, rhs)
                || (is_tautological_bool(lhs)
                    && strip_outer_parens(rhs).eq_ignore_ascii_case("true"))
        }
        "tobetruthy" => is_tautological_bool(lhs),
        "tobefalsy" => strip_outer_parens(lhs).eq_ignore_ascii_case("false"),
        _ => false,
    }
}

fn is_vacuous_call_assertion(code: &str) -> bool {
    let Some(open) = code.find('(') else {
        return false;
    };
    let callee_raw = code[..open].trim();
    if callee_raw.is_empty()
        || callee_raw
            .chars()
            .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':')))
    {
        return false;
    }
    let Some(inner) = strip_balanced_delimiters(code[open..].trim(), '(', ')') else {
        return false;
    };
    let callee = callee_raw.to_ascii_lowercase();
    let args = split_top_level_args(inner);
    if args.is_empty() {
        return false;
    }
    if matches_callee(&callee, TRUE_ASSERT_CALLEES) {
        return check_bool_call_args(&callee, &args, true);
    }
    if matches_callee(&callee, FALSE_ASSERT_CALLEES) {
        return check_bool_call_args(&callee, &args, false);
    }
    if matches_callee(&callee, EQUAL_ASSERT_CALLEES) {
        return check_equal_call_args(&callee, &args);
    }
    false
}

fn matches_callee(callee: &str, patterns: &[&str]) -> bool {
    patterns
        .iter()
        .any(|pat| callee == *pat || callee.ends_with(&format!(".{pat}")))
}

fn check_bool_call_args(callee: &str, args: &[&str], expected_true: bool) -> bool {
    let matches_target = |expr: &str| {
        if expected_true {
            is_tautological_bool(expr)
        } else {
            strip_outer_parens(expr).eq_ignore_ascii_case("false")
        }
    };
    if matches_target(args[0]) {
        return true;
    }
    if args.len() >= 2 && has_leading_context_arg(callee, args[0]) && matches_target(args[1]) {
        return true;
    }
    false
}

fn check_equal_call_args(callee: &str, args: &[&str]) -> bool {
    if args.len() >= 2 && same_constant_literal(args[0], args[1]) {
        return true;
    }
    args.len() >= 3
        && has_leading_context_arg(callee, args[0])
        && same_constant_literal(args[1], args[2])
}

fn has_leading_context_arg(callee: &str, first_arg: &str) -> bool {
    let is_testify = callee.starts_with("assert.") || callee.starts_with("require.");
    is_string_literal(first_arg) || (is_testify && is_simple_ident(first_arg))
}

fn is_tautological_bool(expr: &str) -> bool {
    let clean = strip_outer_parens(expr);
    if clean.eq_ignore_ascii_case("true") {
        return true;
    }
    if let Some(neg) = clean
        .strip_prefix('!')
        .or_else(|| clean.strip_prefix("not "))
        && strip_outer_parens(neg).eq_ignore_ascii_case("false")
    {
        return true;
    }
    for op in ["===", "=="] {
        if let Some((lhs, rhs)) = split_top_level_op(clean, op) {
            return same_constant_literal(lhs, rhs);
        }
    }
    false
}

fn same_constant_literal(left: &str, right: &str) -> bool {
    let (Some(a), Some(b)) = (
        canonical_constant_literal(left),
        canonical_constant_literal(right),
    ) else {
        return false;
    };
    a == b
}

fn canonical_constant_literal(expr: &str) -> Option<String> {
    let clean = strip_outer_parens(expr);
    if clean.eq_ignore_ascii_case("true") {
        return Some("bool:true".to_string());
    }
    if clean.eq_ignore_ascii_case("false") {
        return Some("bool:false".to_string());
    }
    if is_numeric_literal(clean) {
        return Some(format!("num:{}", clean.replace('_', "")));
    }
    if is_string_literal(clean) {
        return Some(format!("str:{}", &clean[1..clean.len() - 1]));
    }
    None
}

fn is_numeric_literal(s: &str) -> bool {
    let body = s.strip_prefix('-').unwrap_or(s);
    if body.is_empty() {
        return false;
    }
    let mut saw_digit = false;
    let mut saw_dot = false;
    for ch in body.chars() {
        match ch {
            '0'..='9' => saw_digit = true,
            '_' => {}
            '.' if !saw_dot => saw_dot = true,
            _ => return false,
        }
    }
    saw_digit
}

fn is_string_literal(s: &str) -> bool {
    let trimmed = s.trim();
    let mut chars = trimmed.chars();
    let Some(quote) = chars.next().filter(|c| matches!(c, '"' | '\'' | '`')) else {
        return false;
    };
    let mut escaped = false;
    let mut closed = false;
    for ch in chars {
        if closed {
            return false;
        }
        match (escaped, ch) {
            (true, _) => escaped = false,
            (false, '\\') => escaped = true,
            (false, c) if c == quote => closed = true,
            _ => {}
        }
    }
    closed && !escaped
}

fn is_simple_ident(s: &str) -> bool {
    let trimmed = s.trim();
    !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn strip_outer_parens(mut expr: &str) -> &str {
    loop {
        expr = expr.trim();
        if let Some(inner) = strip_balanced_delimiters(expr, '(', ')') {
            expr = inner;
        } else {
            return expr;
        }
    }
}

fn strip_balanced_delimiters(s: &str, open: char, close: char) -> Option<&str> {
    let (inner, rest) = take_balanced_group(s, open, close)?;
    rest.trim().is_empty().then_some(inner)
}

fn take_balanced_group(s: &str, open: char, close: char) -> Option<(&str, &str)> {
    let mut chars = s.char_indices();
    if chars.next()?.1 != open {
        return None;
    }
    let mut depth: usize = 1;
    let mut quotes = QuoteScanner::default();
    for (idx, ch) in chars {
        if quotes.step(ch) {
            continue;
        }
        if ch == open {
            depth += 1;
            continue;
        }
        if ch != close {
            continue;
        }
        depth -= 1;
        if depth == 0 {
            return Some((&s[open.len_utf8()..idx], &s[idx + close.len_utf8()..]));
        }
    }
    None
}

fn split_top_level_args(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start: usize = 0;
    let mut depth: usize = 0;
    let mut quotes = QuoteScanner::default();
    for (idx, ch) in s.char_indices() {
        if quotes.step(ch) {
            continue;
        }
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(s[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
    }
    push_non_empty(&mut parts, &s[start..]);
    parts
}

fn split_top_level_op<'a>(s: &'a str, op: &str) -> Option<(&'a str, &'a str)> {
    let mut depth: usize = 0;
    let mut quotes = QuoteScanner::default();
    for (idx, ch) in s.char_indices() {
        if quotes.step(ch) {
            continue;
        }
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 && s[idx..].starts_with(op) => {
                return Some((s[..idx].trim(), s[idx + op.len()..].trim()));
            }
            _ => {}
        }
    }
    None
}
