struct CommentStripper<'a> {
    line: &'a str,
    bytes: &'a [u8],
    is_rust: bool,
    quote: Option<u8>,
    escaped: bool,
    out: String,
}

impl<'a> CommentStripper<'a> {
    fn new(line: &'a str, is_rust: bool) -> Self {
        Self {
            line,
            bytes: line.as_bytes(),
            is_rust,
            quote: None,
            escaped: false,
            out: String::with_capacity(line.len()),
        }
    }

    fn advance_block_comment(&mut self, idx: usize, in_block_comment: &mut bool) -> usize {
        if self.bytes[idx] == b'*' && self.bytes.get(idx + 1) == Some(&b'/') {
            *in_block_comment = false;
            self.out.push(' ');
            idx + 2
        } else {
            idx + 1
        }
    }

    fn advance_quoted(&mut self, idx: usize, active_quote: u8) -> usize {
        let ch = self.line[idx..].chars().next().unwrap();
        self.out.push(ch);
        if self.escaped {
            self.escaped = false;
        } else if ch == '\\' {
            self.escaped = true;
        } else if ch as u32 == u32::from(active_quote) {
            self.quote = None;
        }
        idx + ch.len_utf8()
    }

    fn advance_code(&mut self, idx: usize) -> usize {
        if matches!(self.bytes[idx], b'"' | b'`') {
            self.quote = Some(self.bytes[idx]);
            self.out.push(self.bytes[idx] as char);
            return idx + 1;
        }
        if self.bytes[idx] == b'\'' {
            if !self.is_rust || looks_like_rust_char_literal(&self.line[idx..]) {
                self.quote = Some(b'\'');
            }
            self.out.push('\'');
            return idx + 1;
        }
        let ch = self.line[idx..].chars().next().unwrap();
        self.out.push(ch);
        idx + ch.len_utf8()
    }
}

pub(in crate::check) fn strip_comments_with_state(
    line: &str,
    is_rust: bool,
    in_block_comment: &mut bool,
) -> String {
    let mut stripper = CommentStripper::new(line, is_rust);
    let mut idx = 0;

    while idx < stripper.bytes.len() {
        if *in_block_comment {
            idx = stripper.advance_block_comment(idx, in_block_comment);
            continue;
        }
        if let Some(q) = stripper.quote {
            idx = stripper.advance_quoted(idx, q);
            continue;
        }
        if stripper.bytes[idx] == b'/' && stripper.bytes.get(idx + 1) == Some(&b'*') {
            *in_block_comment = true;
            idx += 2;
            continue;
        }
        if starts_line_comment(stripper.bytes, idx, is_rust) {
            break;
        }
        idx = stripper.advance_code(idx);
    }
    stripper.out
}

fn starts_line_comment(bytes: &[u8], idx: usize, is_rust: bool) -> bool {
    if bytes[idx] == b'/' && bytes.get(idx + 1) == Some(&b'/') {
        return true;
    }
    if bytes[idx] == b'#' && !matches!(bytes.get(idx + 1), Some(b'[' | b'!')) {
        let prev = idx.checked_sub(1).map(|p| bytes[p]);
        let is_rust_raw = is_rust && matches!(prev, Some(b'r' | b'b' | b'#'));
        return !is_rust_raw;
    }
    false
}

pub(in crate::check) fn looks_like_rust_char_literal(slice: &str) -> bool {
    let Some(rest) = slice.strip_prefix('\'') else {
        return false;
    };
    let mut chars = rest.chars();
    match chars.next() {
        Some('\\') => {
            let mut count = 0usize;
            for ch in chars {
                if ch == '\'' {
                    return true;
                }
                count += 1;
                if count > 10 || ch == '\n' {
                    return false;
                }
            }
            false
        }
        Some(ch) if ch != '\'' && ch != '\n' => chars.next() == Some('\''),
        _ => false,
    }
}

pub(in crate::check) fn is_comment_only_line(trimmed: &str) -> bool {
    trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || (trimmed.starts_with('#') && !trimmed.starts_with("#[") && !trimmed.starts_with("#!["))
}
