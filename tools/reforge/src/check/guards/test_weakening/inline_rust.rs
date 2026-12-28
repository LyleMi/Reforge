use super::super::super::ratchets::strip_comments_with_state;

pub(super) fn find_rust_inline_test_spans(source: &str) -> Vec<(usize, usize)> {
    let lines: Vec<&str> = source.lines().collect();
    let mut spans = Vec::new();
    let mut in_block_comment = false;
    let mut pending_test_attr: Option<usize> = None;

    let mut idx = 0;
    while idx < lines.len() {
        let line_no = idx + 1;
        let code = strip_comments_with_state(lines[idx], true, &mut in_block_comment);
        let trimmed = code.trim();
        if trimmed.is_empty() {
            idx += 1;
            continue;
        }
        if is_rust_inline_test_attr(trimmed) {
            pending_test_attr.get_or_insert(line_no);
            if trimmed.contains('{')
                && let Some(start) = pending_test_attr.take()
                && let Some(end) = find_rust_braced_item_end(&lines, idx)
            {
                spans.push((start, end));
                idx = end;
                continue;
            }
            idx += 1;
            continue;
        }
        if let Some(start) = pending_test_attr {
            if trimmed.starts_with("#[") {
                idx += 1;
                continue;
            }
            if starts_rust_test_item(trimmed)
                && let Some(end) = find_rust_braced_item_end(&lines, idx)
            {
                spans.push((start, end));
                pending_test_attr = None;
                idx = end;
                continue;
            }
            if trimmed.ends_with(';') {
                spans.push((start, line_no));
                pending_test_attr = None;
            }
        }
        idx += 1;
    }
    spans
}

fn starts_rust_test_item(trimmed: &str) -> bool {
    trimmed.contains('{')
        || trimmed.starts_with("mod ")
        || trimmed.contains(" fn ")
        || trimmed.starts_with("fn ")
        || trimmed.starts_with("async fn ")
        || trimmed.starts_with("pub ")
}

pub(super) fn is_rust_inline_test_attr(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains("#[cfg(test)]")
        || compact.contains("#[cfg(all(test,")
        || compact.contains("#[test]")
        || compact.contains("::test]")
        || compact.contains("::test(")
}

pub(super) fn line_in_spans(line: usize, spans: &[(usize, usize)]) -> bool {
    spans
        .iter()
        .any(|&(start, end)| line >= start && line <= end)
}

pub(super) fn line_near_spans(line: usize, spans: &[(usize, usize)]) -> bool {
    spans
        .iter()
        .any(|&(start, end)| line >= start.saturating_sub(1) && line <= end + 1)
}

pub(super) fn removed_lines_contain_rust_test_attr(removed: &[(usize, String)]) -> bool {
    removed
        .iter()
        .any(|(_, text)| is_rust_inline_test_attr(text.trim()))
}

pub(super) fn extract_removed_rust_test_lines(removed: &[(usize, String)]) -> Vec<(usize, String)> {
    let Some(first_attr) = removed
        .iter()
        .position(|(_, text)| is_rust_inline_test_attr(text.trim()))
    else {
        return Vec::new();
    };
    removed[first_attr..].to_vec()
}

struct RustItemScanner {
    depth: usize,
    saw_open: bool,
    in_block_comment: bool,
    raw_hashes: Option<usize>,
}

enum LineScanOutcome {
    Continue,
    Complete,
    NoBlock,
}

impl RustItemScanner {
    fn step_in_raw_or_comment(&mut self, bytes: &[u8], pos: usize) -> Option<usize> {
        if let Some(hashes) = self.raw_hashes {
            if bytes[pos] == b'"' && has_n_hashes(&bytes[pos + 1..], hashes) {
                self.raw_hashes = None;
                return Some(pos + 1 + hashes);
            }
            return Some(pos + 1);
        }
        if self.in_block_comment {
            if bytes[pos] == b'*' && bytes.get(pos + 1) == Some(&b'/') {
                self.in_block_comment = false;
                return Some(pos + 2);
            }
            return Some(pos + 1);
        }
        None
    }

    fn scan_line(&mut self, raw: &str) -> LineScanOutcome {
        let bytes = raw.as_bytes();
        let mut pos = 0;
        let mut in_string = false;
        let mut escaped = false;

        while pos < bytes.len() {
            if let Some(next_pos) = self.step_in_raw_or_comment(bytes, pos) {
                pos = next_pos;
                continue;
            }
            if in_string {
                pos = step_quoted_byte(bytes[pos], pos, &mut in_string, &mut escaped);
                continue;
            }
            if bytes[pos] == b'/' && bytes.get(pos + 1) == Some(&b'/') {
                break;
            }
            if bytes[pos] == b'/' && bytes.get(pos + 1) == Some(&b'*') {
                self.in_block_comment = true;
                pos += 2;
                continue;
            }
            if let Some((hashes, advance)) = parse_rust_raw_string_open(&bytes[pos..]) {
                self.raw_hashes = Some(hashes);
                pos += advance;
                continue;
            }
            if let Some(outcome) = self.step_code_byte(raw, bytes, &mut pos, &mut in_string) {
                return outcome;
            }
        }
        LineScanOutcome::Continue
    }

    fn step_code_byte(
        &mut self,
        raw: &str,
        bytes: &[u8],
        pos: &mut usize,
        in_string: &mut bool,
    ) -> Option<LineScanOutcome> {
        match bytes[*pos] {
            b'"' => {
                *in_string = true;
                *pos += 1;
            }
            b'\'' => *pos += rust_char_literal_byte_len(&raw[*pos..]).unwrap_or(1),
            b'{' => {
                self.depth += 1;
                self.saw_open = true;
                *pos += 1;
            }
            b'}' => {
                self.depth = self.depth.saturating_sub(1);
                *pos += 1;
                if self.saw_open && self.depth == 0 {
                    return Some(LineScanOutcome::Complete);
                }
            }
            b';' if !self.saw_open => return Some(LineScanOutcome::NoBlock),
            _ => *pos += 1,
        }
        None
    }
}

fn step_quoted_byte(byte: u8, pos: usize, in_string: &mut bool, escaped: &mut bool) -> usize {
    if *escaped {
        *escaped = false;
    } else if byte == b'\\' {
        *escaped = true;
    } else if byte == b'"' {
        *in_string = false;
    }
    pos + 1
}

fn find_rust_braced_item_end(lines: &[&str], start_idx: usize) -> Option<usize> {
    let mut state = RustItemScanner {
        depth: 0,
        saw_open: false,
        in_block_comment: false,
        raw_hashes: None,
    };

    for (idx, raw) in lines.iter().enumerate().skip(start_idx) {
        match state.scan_line(raw) {
            LineScanOutcome::Continue => {}
            LineScanOutcome::Complete => return Some(idx + 1),
            LineScanOutcome::NoBlock => return None,
        }
    }
    state.saw_open.then_some(lines.len())
}

fn parse_rust_raw_string_open(slice: &[u8]) -> Option<(usize, usize)> {
    let mut pos = 0;
    if slice.first() == Some(&b'b') {
        pos += 1;
    }
    if slice.get(pos) != Some(&b'r') {
        return None;
    }
    pos += 1;
    let mut hashes = 0;
    while slice.get(pos) == Some(&b'#') {
        hashes += 1;
        pos += 1;
    }
    (slice.get(pos) == Some(&b'"')).then_some((hashes, pos + 1))
}

fn has_n_hashes(slice: &[u8], n: usize) -> bool {
    slice.len() >= n && slice[..n].iter().all(|b| *b == b'#')
}

fn rust_char_literal_byte_len(slice: &str) -> Option<usize> {
    let rest = slice.strip_prefix('\'')?;
    let mut chars = rest.char_indices();
    match chars.next()? {
        (_, '\\') => {
            let mut count = 0usize;
            for (idx, ch) in chars {
                if ch == '\'' {
                    return Some(1 + idx + 1);
                }
                count += 1;
                if count > 10 || ch == '\n' {
                    return None;
                }
            }
            None
        }
        (_, ch) if ch != '\'' && ch != '\n' => {
            let (close_idx, close_ch) = chars.next()?;
            (close_ch == '\'').then_some(1 + close_idx + 1)
        }
        _ => None,
    }
}
