use crate::lang::LanguageFamily;

pub(super) fn detect_js_empty_catch(lines: &[&str], index: usize) -> bool {
    let trimmed = lines[index].trim();
    if trimmed.starts_with(['/', '*']) {
        return false;
    }
    let family = Some(LanguageFamily::JavaScriptTypeScript);
    let code =
        crate::detectors::facts::strip_code_line_literals_and_comments_for_family(trimmed, family);
    let Some(after_catch) = extract_js_catch_clause_tail(&code) else {
        return false;
    };
    let Some(brace_offset) = after_catch.find('{') else {
        return false;
    };
    catch_body_is_empty(lines, index, after_catch, brace_offset)
}

#[derive(Default)]
struct CatchBlockState {
    depth: usize,
    has_content: bool,
    quote: Option<char>,
    block_comment: bool,
    escaped: bool,
}

impl CatchBlockState {
    fn feed_line(&mut self, chars: &[char]) -> bool {
        let mut index = 0;
        let mut line_comment = false;
        while index < chars.len() {
            let ch = chars[index];
            if self.consume_comment_or_string(ch, chars, &mut index, &mut line_comment) {
                if self.depth == 0 {
                    return true;
                }
                continue;
            }
            match ch {
                '{' => {
                    self.depth += 1;
                    self.has_content = true;
                }
                '}' => {
                    if self.depth <= 1 {
                        return self.depth == 1 && !self.has_content;
                    }
                    self.depth -= 1;
                    self.has_content = true;
                }
                ch if !ch.is_whitespace() => self.has_content = true,
                _ => {}
            }
            index += 1;
        }
        false
    }

    fn consume_comment_or_string(
        &mut self,
        ch: char,
        chars: &[char],
        index: &mut usize,
        line_comment: &mut bool,
    ) -> bool {
        if *line_comment {
            return self.consume_line_comment(index);
        }
        if self.block_comment {
            return self.consume_block_comment(ch, chars, index);
        }
        if let Some(active) = self.quote {
            return self.consume_quoted(ch, active, index);
        }
        self.start_comment_or_string(ch, chars, index, line_comment)
    }

    fn consume_line_comment(&mut self, index: &mut usize) -> bool {
        self.has_content = true;
        *index += 1;
        true
    }

    fn consume_block_comment(&mut self, ch: char, chars: &[char], index: &mut usize) -> bool {
        self.has_content = true;
        if ch == '*' && chars.get(*index + 1) == Some(&'/') {
            self.block_comment = false;
            *index += 2;
        } else {
            *index += 1;
        }
        true
    }

    fn consume_quoted(&mut self, ch: char, active: char, index: &mut usize) -> bool {
        self.has_content = true;
        if self.escaped {
            self.escaped = false;
        } else if ch == '\\' {
            self.escaped = true;
        } else if ch == active {
            self.quote = None;
        }
        *index += 1;
        true
    }

    fn start_comment_or_string(
        &mut self,
        ch: char,
        chars: &[char],
        index: &mut usize,
        line_comment: &mut bool,
    ) -> bool {
        if ch == '/' && chars.get(*index + 1) == Some(&'/') {
            self.has_content = true;
            *line_comment = true;
            *index += 1;
            return true;
        }
        if ch == '/' && chars.get(*index + 1) == Some(&'*') {
            self.has_content = true;
            self.block_comment = true;
            *index += 2;
            return true;
        }
        if !matches!(ch, '"' | '\'' | '`') {
            return false;
        }
        self.has_content = true;
        self.quote = Some(ch);
        *index += 1;
        true
    }
}

fn catch_body_is_empty(
    lines: &[&str],
    index: usize,
    after_catch: &str,
    brace_offset: usize,
) -> bool {
    let mut state = CatchBlockState {
        depth: 1,
        ..CatchBlockState::default()
    };
    for (offset, raw_line) in lines[index..].iter().enumerate().take(20) {
        let chars = if offset == 0 {
            after_catch[brace_offset + 1..].chars().collect::<Vec<_>>()
        } else {
            raw_line.chars().collect::<Vec<_>>()
        };
        if state.feed_line(&chars) {
            return !state.has_content;
        }
        if state.depth == 0 {
            return false;
        }
    }
    false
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
