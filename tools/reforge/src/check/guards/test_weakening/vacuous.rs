use super::super::super::ratchets::looks_like_rust_char_literal;
use super::looks_like_rust_lifetime;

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

struct QuoteScanner {
    quote: Option<char>,
    escaped: bool,
    is_rust: bool,
}

impl QuoteScanner {
    fn new(is_rust: bool) -> Self {
        Self {
            quote: None,
            escaped: false,
            is_rust,
        }
    }

    /// Advances past `chars[idx]`. Returns `true` when `ch` is inside or terminates a quoted literal.
    fn step(&mut self, chars: &[char], idx: usize) -> bool {
        let ch = chars[idx];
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
        if matches!(ch, '"' | '`') {
            self.quote = Some(ch);
            return true;
        }
        if ch == '\'' {
            let tail: String = chars[idx..].iter().collect();
            let is_lifetime = (self.is_rust && !looks_like_rust_char_literal(&tail))
                || looks_like_rust_lifetime(chars, idx);
            if !is_lifetime {
                self.quote = Some('\'');
                return true;
            }
        }
        false
    }
}

pub(super) fn is_vacuous_assertion(trimmed: &str, is_rust: bool) -> bool {
    let code = strip_trailing_comment(trimmed, is_rust).trim();
    if code.is_empty() {
        return false;
    }
    split_top_level_statements(code, is_rust)
        .into_iter()
        .any(|stmt| is_vacuous_statement(stmt, is_rust))
}

fn is_vacuous_statement(stmt: &str, is_rust: bool) -> bool {
    let code = stmt.trim().trim_end_matches(';').trim();
    if code.is_empty() {
        return false;
    }
    if is_vacuous_rust_macro(code)
        || is_vacuous_python_assert(code, is_rust)
        || is_vacuous_expect_chain(code, is_rust)
        || is_vacuous_call_assertion(code, is_rust)
    {
        return true;
    }
    if let Some((_, after_colon)) = code.split_once(':') {
        let tail = after_colon.trim();
        if tail.starts_with("assert") && is_vacuous_python_assert(tail, is_rust) {
            return true;
        }
    }
    false
}

fn split_top_level_statements(code: &str, is_rust: bool) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start: usize = 0;
    let mut paren_stack: Vec<usize> = vec![0];
    let mut quotes = QuoteScanner::new(is_rust);
    let indexed: Vec<(usize, char)> = code.char_indices().collect();
    let chars: Vec<char> = indexed.iter().map(|&(_, c)| c).collect();
    for (pos, &(byte_idx, ch)) in indexed.iter().enumerate() {
        if quotes.step(&chars, pos) {
            continue;
        }
        match ch {
            '(' | '[' => {
                if let Some(top) = paren_stack.last_mut() {
                    *top += 1;
                }
            }
            ')' | ']' => {
                if let Some(top) = paren_stack.last_mut() {
                    *top = top.saturating_sub(1);
                }
            }
            '{' => {
                push_non_empty(&mut parts, &code[start..byte_idx]);
                start = byte_idx + 1;
                paren_stack.push(0);
            }
            '}' => {
                push_non_empty(&mut parts, &code[start..byte_idx]);
                start = byte_idx + 1;
                if paren_stack.len() > 1 {
                    paren_stack.pop();
                }
            }
            ';' if paren_stack.last().copied().unwrap_or(0) == 0 => {
                push_non_empty(&mut parts, &code[start..byte_idx]);
                start = byte_idx + 1;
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

fn strip_trailing_comment(line: &str, is_rust: bool) -> &str {
    let bytes = line.as_bytes();
    let mut quotes = QuoteScanner::new(is_rust);
    let indexed: Vec<(usize, char)> = line.char_indices().collect();
    let chars: Vec<char> = indexed.iter().map(|&(_, c)| c).collect();
    for (pos, &(byte_idx, ch)) in indexed.iter().enumerate() {
        if quotes.step(&chars, pos) {
            continue;
        }
        let next = bytes.get(byte_idx + 1).copied();
        if (ch == '/' && next == Some(b'/'))
            || (ch == '#' && next != Some(b'[') && next != Some(b'!'))
        {
            return &line[..byte_idx];
        }
    }
    line
}

fn is_vacuous_rust_macro(code: &str) -> bool {
    for prefix in ["assert!", "debug_assert!"] {
        if let Some(inner) = strip_macro_args(code, prefix, true) {
            let args = split_top_level_args(inner, true);
            return args
                .first()
                .is_some_and(|expr| is_tautological_bool(expr, true));
        }
    }
    for prefix in ["assert_eq!", "debug_assert_eq!"] {
        if let Some(inner) = strip_macro_args(code, prefix, true) {
            let args = split_top_level_args(inner, true);
            return args.len() >= 2 && same_constant_literal(args[0], args[1]);
        }
    }
    false
}

fn strip_macro_args<'a>(code: &'a str, prefix: &str, is_rust: bool) -> Option<&'a str> {
    let rest = code.strip_prefix(prefix)?.trim();
    strip_balanced_delimiters(rest, '(', ')', is_rust)
        .or_else(|| strip_balanced_delimiters(rest, '[', ']', is_rust))
}

fn is_vacuous_python_assert(code: &str, is_rust: bool) -> bool {
    let Some(rest) = code.strip_prefix("assert") else {
        return false;
    };
    if !rest.starts_with(char::is_whitespace) && !rest.starts_with('(') {
        return false;
    }
    let expr = rest.trim();
    let args = split_top_level_args(expr, is_rust);
    let cond = args.first().copied().unwrap_or(expr);
    is_tautological_bool(cond, is_rust)
}

fn is_vacuous_expect_chain(code: &str, is_rust: bool) -> bool {
    let Some(rest) = code.strip_prefix("expect") else {
        return false;
    };
    let Some((lhs, tail)) = take_balanced_group(rest.trim_start(), '(', ')', is_rust) else {
        return false;
    };
    let Some(chain) = tail.trim_start().strip_prefix('.') else {
        return false;
    };
    let Some(open) = chain.find('(') else {
        return false;
    };
    let matcher = chain[..open].trim().to_ascii_lowercase();
    let Some(rhs) = strip_balanced_delimiters(chain[open..].trim(), '(', ')', is_rust) else {
        return false;
    };
    match matcher.as_str() {
        "tobe" | "toequal" | "tostrictequal" | "toeq" => {
            same_constant_literal(lhs, rhs)
                || (is_tautological_bool(lhs, is_rust)
                    && strip_outer_parens(rhs, is_rust).eq_ignore_ascii_case("true"))
        }
        "tobetruthy" => is_tautological_bool(lhs, is_rust),
        "tobefalsy" => strip_outer_parens(lhs, is_rust).eq_ignore_ascii_case("false"),
        _ => false,
    }
}

fn is_vacuous_call_assertion(code: &str, is_rust: bool) -> bool {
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
    let Some(inner) = strip_balanced_delimiters(code[open..].trim(), '(', ')', is_rust) else {
        return false;
    };
    let callee = callee_raw.to_ascii_lowercase();
    let args = split_top_level_args(inner, is_rust);
    if args.is_empty() {
        return false;
    }
    if matches_callee(&callee, TRUE_ASSERT_CALLEES) {
        return check_bool_call_args(&callee, &args, true, is_rust);
    }
    if matches_callee(&callee, FALSE_ASSERT_CALLEES) {
        return check_bool_call_args(&callee, &args, false, is_rust);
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

fn check_bool_call_args(callee: &str, args: &[&str], expected_true: bool, is_rust: bool) -> bool {
    let matches_target = |expr: &str| {
        if expected_true {
            is_tautological_bool(expr, is_rust)
        } else {
            strip_outer_parens(expr, is_rust).eq_ignore_ascii_case("false")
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

fn is_tautological_bool(expr: &str, is_rust: bool) -> bool {
    let clean = strip_outer_parens(expr, is_rust);
    if clean.eq_ignore_ascii_case("true") {
        return true;
    }
    if let Some(neg) = clean
        .strip_prefix('!')
        .or_else(|| clean.strip_prefix("not "))
        && strip_outer_parens(neg, is_rust).eq_ignore_ascii_case("false")
    {
        return true;
    }
    for op in ["===", "=="] {
        if let Some((lhs, rhs)) = split_top_level_op(clean, op, is_rust) {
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
    let clean = strip_outer_parens(expr, false);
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

fn strip_outer_parens(mut expr: &str, is_rust: bool) -> &str {
    loop {
        expr = expr.trim();
        if let Some(inner) = strip_balanced_delimiters(expr, '(', ')', is_rust) {
            expr = inner;
        } else {
            return expr;
        }
    }
}

fn strip_balanced_delimiters(s: &str, open: char, close: char, is_rust: bool) -> Option<&str> {
    let (inner, rest) = take_balanced_group(s, open, close, is_rust)?;
    rest.trim().is_empty().then_some(inner)
}

fn take_balanced_group(s: &str, open: char, close: char, is_rust: bool) -> Option<(&str, &str)> {
    let indexed: Vec<(usize, char)> = s.char_indices().collect();
    let chars: Vec<char> = indexed.iter().map(|&(_, c)| c).collect();
    if chars.first().copied() != Some(open) {
        return None;
    }
    let mut depth: usize = 1;
    let mut quotes = QuoteScanner::new(is_rust);
    for (pos, &(byte_idx, ch)) in indexed.iter().enumerate().skip(1) {
        if quotes.step(&chars, pos) {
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
            return Some((
                &s[open.len_utf8()..byte_idx],
                &s[byte_idx + close.len_utf8()..],
            ));
        }
    }
    None
}

fn split_top_level_args(s: &str, is_rust: bool) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start: usize = 0;
    let mut depth: usize = 0;
    let mut quotes = QuoteScanner::new(is_rust);
    let indexed: Vec<(usize, char)> = s.char_indices().collect();
    let chars: Vec<char> = indexed.iter().map(|&(_, c)| c).collect();
    for (pos, &(byte_idx, ch)) in indexed.iter().enumerate() {
        if quotes.step(&chars, pos) {
            continue;
        }
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(s[start..byte_idx].trim());
                start = byte_idx + 1;
            }
            _ => {}
        }
    }
    push_non_empty(&mut parts, &s[start..]);
    parts
}

fn split_top_level_op<'a>(s: &'a str, op: &str, is_rust: bool) -> Option<(&'a str, &'a str)> {
    let mut depth: usize = 0;
    let mut quotes = QuoteScanner::new(is_rust);
    let indexed: Vec<(usize, char)> = s.char_indices().collect();
    let chars: Vec<char> = indexed.iter().map(|&(_, c)| c).collect();
    for (pos, &(byte_idx, ch)) in indexed.iter().enumerate() {
        if quotes.step(&chars, pos) {
            continue;
        }
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 && s[byte_idx..].starts_with(op) => {
                return Some((s[..byte_idx].trim(), s[byte_idx + op.len()..].trim()));
            }
            _ => {}
        }
    }
    None
}
