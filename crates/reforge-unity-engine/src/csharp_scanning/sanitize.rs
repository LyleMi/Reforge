/// Replaces comments and string/char literal bodies while preserving line count
/// (normalizing CRLF to LF) so line numbers remain exact and UTF-8 char boundaries
/// are never violated.
pub(super) fn strip_comments_and_strings(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < chars.len() {
        i = advance_sanitized(&chars, i, &mut out);
    }
    out
}

fn advance_sanitized(chars: &[char], i: usize, out: &mut String) -> usize {
    let c = chars[i];
    if c == '\r' {
        return i + 1;
    }
    if let Some(next) = try_skip_comment(chars, i, out) {
        return next;
    }
    if let Some(next) = try_skip_string_or_char(chars, i, out) {
        return next;
    }
    out.push(c);
    i + 1
}

fn try_skip_comment(chars: &[char], i: usize, out: &mut String) -> Option<usize> {
    if chars[i] != '/' {
        return None;
    }
    match chars.get(i + 1) {
        Some('/') => Some(skip_line_comment(chars, i + 2)),
        Some('*') => Some(skip_block_comment(chars, i + 2, out)),
        _ => None,
    }
}

fn try_skip_string_or_char(chars: &[char], i: usize, out: &mut String) -> Option<usize> {
    let c = chars[i];
    if starts_raw_string(chars, i) {
        return Some(skip_raw_string(chars, i, out));
    }
    if starts_verbatim_string(chars, i) {
        return Some(skip_verbatim_string(chars, i, out));
    }
    if c == '"' {
        return Some(skip_quoted_literal(chars, i, '"', out));
    }
    if c == '$' && chars.get(i + 1) == Some(&'"') {
        return Some(skip_quoted_literal(chars, i + 1, '"', out));
    }
    if c == '\'' {
        return Some(skip_quoted_literal(chars, i, '\'', out));
    }
    None
}

fn skip_line_comment(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i] != '\n' {
        i += 1;
    }
    i
}

fn skip_block_comment(chars: &[char], mut i: usize, out: &mut String) -> usize {
    while i < chars.len() {
        if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
            i += 2;
            break;
        }
        if chars[i] == '\n' {
            out.push('\n');
        }
        i += 1;
    }
    out.push(' ');
    i
}

fn starts_raw_string(chars: &[char], i: usize) -> bool {
    chars.get(i) == Some(&'"')
        && chars.get(i + 1) == Some(&'"')
        && chars.get(i + 2) == Some(&'"')
}

fn skip_raw_string(chars: &[char], mut i: usize, out: &mut String) -> usize {
    let mut quote_count = 0;
    while chars.get(i + quote_count) == Some(&'"') {
        quote_count += 1;
    }
    out.push('"');
    i += quote_count;
    while i < chars.len() {
        if chars[i] != '"' {
            if chars[i] == '\n' {
                out.push('\n');
            }
            i += 1;
            continue;
        }
        let mut run = 0;
        while chars.get(i + run) == Some(&'"') {
            run += 1;
        }
        if run >= quote_count {
            i += quote_count;
            break;
        }
        i += run;
    }
    out.push('"');
    i
}

fn starts_verbatim_string(chars: &[char], i: usize) -> bool {
    matches!(
        (chars.get(i), chars.get(i + 1), chars.get(i + 2)),
        (Some('@'), Some('"'), _)
            | (Some('$'), Some('@'), Some('"'))
            | (Some('@'), Some('$'), Some('"'))
    )
}

fn skip_verbatim_string(chars: &[char], mut i: usize, out: &mut String) -> usize {
    while i < chars.len() && chars[i] != '"' {
        i += 1;
    }
    out.push('"');
    i += 1;
    while i < chars.len() {
        if chars[i] == '"' && chars.get(i + 1) == Some(&'"') {
            i += 2;
            continue;
        }
        if chars[i] == '"' {
            i += 1;
            break;
        }
        if chars[i] == '\n' {
            out.push('\n');
        }
        i += 1;
    }
    out.push('"');
    i
}

fn skip_quoted_literal(chars: &[char], start: usize, delim: char, out: &mut String) -> usize {
    out.push(delim);
    let mut i = start + 1;
    while i < chars.len() && chars[i] != '\n' {
        if chars[i] == '\\' && i + 1 < chars.len() {
            i += 2;
            continue;
        }
        if chars[i] == delim {
            i += 1;
            break;
        }
        i += 1;
    }
    out.push(delim);
    i
}
