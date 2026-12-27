pub(super) fn find_inline_rust_mod_span(lines: &[&str], cfg_idx: usize) -> Option<(usize, usize)> {
    let mut cursor = cfg_idx + 1;
    while cursor < lines.len() {
        let trimmed = lines[cursor].trim();
        if trimmed.is_empty() || trimmed.starts_with("#[") || trimmed.starts_with("//") {
            cursor += 1;
            continue;
        }
        let after_vis = strip_inline_mod_visibility(trimmed);
        if !after_vis.starts_with("mod ") || !after_vis.contains('{') {
            return None;
        }
        let mut depth: isize = 0;
        let mut saw_open = false;
        let mut state = RustBraceScanState::default();
        for (offset, line) in lines[cursor..].iter().enumerate() {
            let (delta, opened) = state.scan_line(line);
            depth += delta;
            saw_open |= opened;
            if saw_open && depth <= 0 {
                return Some((cursor, cursor + offset));
            }
        }
        return Some((cursor, lines.len() - 1));
    }
    None
}

fn strip_inline_mod_visibility(trimmed: &str) -> &str {
    if let Some(rest) = trimmed.strip_prefix("pub(")
        && let Some((_, after)) = rest.split_once(')')
    {
        return after.trim_start();
    }
    trimmed.strip_prefix("pub ").map_or(trimmed, str::trim_start)
}

#[derive(Default)]
struct RustBraceScanState {
    block_comment_depth: usize,
    in_string: bool,
    raw_string_hashes: Option<usize>,
}

impl RustBraceScanState {
    fn scan_line(&mut self, line: &str) -> (isize, bool) {
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut delta = 0isize;
        let mut opened = false;

        while i < bytes.len() {
            if let Some(next_i) = self.advance_active_state(bytes, i) {
                i = next_i;
                continue;
            }
            if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
                break;
            }
            if let Some(next_i) = self.try_enter_literal_or_comment(bytes, i) {
                i = next_i;
                continue;
            }
            match bytes[i] {
                b'{' => {
                    delta += 1;
                    opened = true;
                }
                b'}' => delta -= 1,
                _ => {}
            }
            i += 1;
        }
        (delta, opened)
    }

    fn advance_active_state(&mut self, bytes: &[u8], i: usize) -> Option<usize> {
        if self.block_comment_depth > 0 {
            return Some(self.advance_block_comment(bytes, i));
        }
        if let Some(hashes) = self.raw_string_hashes {
            return Some(self.advance_raw_string(bytes, i, hashes));
        }
        if self.in_string {
            return Some(self.advance_string(bytes, i));
        }
        None
    }

    fn try_enter_literal_or_comment(&mut self, bytes: &[u8], i: usize) -> Option<usize> {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            self.block_comment_depth = 1;
            return Some(i + 2);
        }
        if let Some((hashes, next_i)) = try_open_rust_raw_string(bytes, i) {
            self.raw_string_hashes = Some(hashes);
            return Some(next_i);
        }
        if bytes[i] == b'"' {
            self.in_string = true;
            return Some(i + 1);
        }
        if matches!(bytes[i], b'b' | b'c') && bytes.get(i + 1) == Some(&b'"') {
            self.in_string = true;
            return Some(i + 2);
        }
        if bytes[i] == b'b' && bytes.get(i + 1) == Some(&b'\'') {
            return skip_rust_char_literal_bytes(bytes, i + 1);
        }
        if bytes[i] == b'\'' {
            return skip_rust_char_literal_bytes(bytes, i);
        }
        None
    }

    fn advance_block_comment(&mut self, bytes: &[u8], i: usize) -> usize {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            self.block_comment_depth += 1;
            return i + 2;
        }
        if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
            self.block_comment_depth -= 1;
            return i + 2;
        }
        i + 1
    }

    fn advance_raw_string(&mut self, bytes: &[u8], i: usize, hashes: usize) -> usize {
        if bytes[i] == b'"'
            && (0..hashes).all(|offset| bytes.get(i + 1 + offset) == Some(&b'#'))
        {
            self.raw_string_hashes = None;
            return i + 1 + hashes;
        }
        i + 1
    }

    fn advance_string(&mut self, bytes: &[u8], i: usize) -> usize {
        if bytes[i] == b'\\' {
            return (i + 2).min(bytes.len());
        }
        if bytes[i] == b'"' {
            self.in_string = false;
        }
        i + 1
    }
}

fn try_open_rust_raw_string(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    let mut i = start;
    if matches!(bytes.get(i), Some(b'b' | b'c')) {
        i += 1;
    }
    if bytes.get(i) != Some(&b'r') {
        return None;
    }
    if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        return None;
    }
    i += 1;
    let mut hashes = 0usize;
    while bytes.get(i) == Some(&b'#') {
        hashes += 1;
        i += 1;
    }
    (bytes.get(i) == Some(&b'"')).then_some((hashes, i + 1))
}

fn skip_rust_char_literal_bytes(bytes: &[u8], start: usize) -> Option<usize> {
    let len = bytes.len();
    if start + 2 >= len {
        return None;
    }
    if bytes[start + 1] == b'\\' {
        let mut i = start + 2;
        while i < len && i <= start + 12 {
            if bytes[i] == b'\'' {
                return Some(i + 1);
            }
            if bytes[i] == b'\n' {
                return None;
            }
            i += 1;
        }
        return None;
    }
    let rest = std::str::from_utf8(&bytes[start + 1..]).ok()?;
    let ch = rest.chars().next()?;
    let after = start + 1 + ch.len_utf8();
    (bytes.get(after) == Some(&b'\'')).then_some(after + 1)
}
