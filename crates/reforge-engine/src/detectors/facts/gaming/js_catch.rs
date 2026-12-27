use crate::lang::LanguageFamily;

use super::multi_lang::is_substantive_comment;

pub(super) fn detect_js_silent_swallow(lines: &[&str], index: usize) -> Option<String> {
    let trimmed = lines[index].trim();
    if trimmed.starts_with(['/', '*']) {
        return None;
    }
    let (body_start_line, first_tail) = find_js_catch_body_start(lines, index, trimmed)?;
    let body = collect_catch_body(lines, body_start_line, first_tail)?;
    classify_catch_body(&body)
}

/// Locate the `{` opening a JS/TS `catch` block using exact UTF-8 byte offsets
/// into the original line (never slicing with offsets computed on a stripped copy).
fn find_js_catch_body_start<'a>(
    lines: &[&'a str],
    index: usize,
    trimmed: &'a str,
) -> Option<(usize, &'a str)> {
    let catch_end_byte = find_catch_keyword_end_byte(trimmed)?;
    if let Some(brace_byte) = find_catch_open_brace_in_line(trimmed, catch_end_byte) {
        return Some((index, &trimmed[brace_byte + 1..]));
    }
    // Handle `catch (err)\n{` where opening brace is on the next line.
    if let Some(next_line) = lines.get(index + 1) {
        let next_trimmed = next_line.trim();
        if let Some(after_brace) = next_trimmed.strip_prefix('{') {
            return Some((index + 1, after_brace));
        }
    }
    None
}

/// Skips a JS line comment (`//...` -> `bytes.len()`), block comment (`/*...*/`),
/// or quoted string/template literal starting at `i`. Returns `None` if `bytes[i]`
/// does not begin a comment or string literal.
fn skip_js_comment_or_string(bytes: &[u8], i: usize) -> Option<usize> {
    let len = bytes.len();
    let b = bytes[i];
    if b == b'/' && i + 1 < len {
        if bytes[i + 1] == b'/' {
            return Some(len);
        }
        if bytes[i + 1] == b'*' {
            return Some(skip_block_comment_bytes(bytes, i + 2));
        }
    }
    if matches!(b, b'"' | b'\'' | b'`') {
        return Some(skip_quoted_bytes(bytes, i + 1, b));
    }
    None
}

fn skip_block_comment_bytes(bytes: &[u8], mut i: usize) -> usize {
    let len = bytes.len();
    while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
        i += 1;
    }
    (i + 2).min(len)
}

fn skip_quoted_bytes(bytes: &[u8], mut i: usize, quote: u8) -> usize {
    let len = bytes.len();
    while i < len {
        if bytes[i] == b'\\' {
            i = (i + 2).min(len);
            continue;
        }
        let found = bytes[i] == quote;
        i += 1;
        if found {
            break;
        }
    }
    i
}

fn is_catch_keyword_at(line: &str, bytes: &[u8], i: usize) -> bool {
    if !line[i..].starts_with("catch") {
        return false;
    }
    let before = i.checked_sub(1).and_then(|idx| bytes.get(idx)).copied();
    let after = bytes.get(i + 5).copied();
    // Reject `.catch(...)` promise methods and identifiers like `catchAll`.
    let valid_before = before.is_none_or(|ch| ch == b'}' || ch.is_ascii_whitespace());
    let valid_after = after.is_none_or(|ch| ch == b'(' || ch == b'{' || ch.is_ascii_whitespace());
    valid_before && valid_after
}

fn find_catch_keyword_end_byte(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if let Some(next_i) = skip_js_comment_or_string(bytes, i) {
            i = next_i;
            continue;
        }
        if is_catch_keyword_at(line, bytes, i) {
            return Some(i + 5);
        }
        let ch = line[i..].chars().next()?;
        i += ch.len_utf8();
    }

    None
}

fn find_catch_open_brace_in_line(line: &str, start_byte: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = start_byte;
    let mut paren_depth = 0usize;

    while i < bytes.len() {
        if let Some(next_i) = skip_js_comment_or_string(bytes, i) {
            i = next_i;
            continue;
        }
        match bytes[i] {
            b'(' => paren_depth += 1,
            b')' => paren_depth = paren_depth.saturating_sub(1),
            b'{' if paren_depth == 0 => return Some(i),
            _ => {}
        }
        let ch = line[i..].chars().next()?;
        i += ch.len_utf8();
    }
    None
}

fn collect_catch_body(lines: &[&str], start_line: usize, first_tail: &str) -> Option<String> {
    let mut state = CatchBodyState {
        depth: 1,
        in_block_comment: false,
        body: String::new(),
    };
    for chunk in
        std::iter::once(first_tail).chain(lines[start_line + 1..].iter().take(19).copied())
    {
        if state.append_chunk_until_close(chunk) {
            return Some(state.body);
        }
        state.body.push('\n');
    }
    None
}

struct CatchBodyState {
    depth: usize,
    in_block_comment: bool,
    body: String,
}

impl CatchBodyState {
    fn append_chunk_until_close(&mut self, chunk: &str) -> bool {
        let chars: Vec<char> = chunk.chars().collect();
        let mut quote: Option<char> = None;
        let mut i = 0;

        while i < chars.len() {
            if self.in_block_comment {
                i = self.advance_block_comment(&chars, i);
                continue;
            }
            if let Some(q) = quote {
                i = self.advance_quoted(&chars, i, q, &mut quote);
                continue;
            }
            match self.advance_code_char(&chars, i, &mut quote) {
                ChunkStep::Continue(next_i) => i = next_i,
                ChunkStep::EndOfLine => return false,
                ChunkStep::Closed => return true,
            }
        }
        false
    }

    fn advance_block_comment(&mut self, chars: &[char], i: usize) -> usize {
        let ch = chars[i];
        self.body.push(ch);
        if ch == '*' && chars.get(i + 1) == Some(&'/') {
            self.body.push('/');
            self.in_block_comment = false;
            return i + 2;
        }
        i + 1
    }

    fn advance_quoted(
        &mut self,
        chars: &[char],
        i: usize,
        quote_char: char,
        quote: &mut Option<char>,
    ) -> usize {
        let ch = chars[i];
        self.body.push(ch);
        if ch == '\\'
            && let Some(&escaped) = chars.get(i + 1)
        {
            self.body.push(escaped);
            return i + 2;
        }
        if ch == quote_char {
            *quote = None;
        }
        i + 1
    }

    fn advance_code_char(
        &mut self,
        chars: &[char],
        i: usize,
        quote: &mut Option<char>,
    ) -> ChunkStep {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();
        if ch == '/' && next == Some('/') {
            self.body.extend(&chars[i..]);
            return ChunkStep::EndOfLine;
        }
        if ch == '/' && next == Some('*') {
            self.body.push_str("/*");
            self.in_block_comment = true;
            return ChunkStep::Continue(i + 2);
        }
        if matches!(ch, '"' | '\'' | '`') {
            *quote = Some(ch);
            self.body.push(ch);
            return ChunkStep::Continue(i + 1);
        }
        if ch == '{' {
            self.depth += 1;
        } else if ch == '}' {
            self.depth = self.depth.saturating_sub(1);
            if self.depth == 0 {
                return ChunkStep::Closed;
            }
        }
        self.body.push(ch);
        ChunkStep::Continue(i + 1)
    }
}

enum ChunkStep {
    Continue(usize),
    EndOfLine,
    Closed,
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
