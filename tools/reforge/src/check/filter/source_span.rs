use std::path::Path;

use super::super::ratchets::{looks_like_rust_char_literal, strip_comments_with_state};

pub(super) fn infer_source_symbol_span(
    root: &Path,
    rel_path: &str,
    start_line: usize,
) -> Option<usize> {
    if start_line == 0 {
        return None;
    }
    let source = std::fs::read_to_string(root.join(rel_path)).ok()?;
    let lines: Vec<&str> = source.lines().collect();
    if start_line > lines.len() {
        return None;
    }
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let end_line = match ext.as_str() {
        "py" => infer_python_block_end(&lines, start_line),
        "rb" => infer_ruby_block_end(&lines, start_line),
        "lean" => infer_lean_block_end(&lines, start_line),
        _ => infer_brace_block_end(&lines, start_line, ext == "rs"),
    }?;
    Some(end_line.saturating_sub(start_line) + 1)
}

fn infer_python_block_end(lines: &[&str], start_line: usize) -> Option<usize> {
    let mut header_idx = start_line - 1;
    while header_idx < lines.len() {
        let trimmed = lines[header_idx].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('@') {
            header_idx += 1;
            continue;
        }
        break;
    }
    if header_idx >= lines.len() {
        return None;
    }
    let base_indent = leading_indent(lines[header_idx]);
    let mut idx = header_idx;
    let mut paren_depth = 0usize;
    while idx < lines.len() {
        let code = strip_comments_with_state(lines[idx], false, &mut false);
        for ch in code.chars() {
            match ch {
                '(' | '[' | '{' => paren_depth += 1,
                ')' | ']' | '}' => paren_depth = paren_depth.saturating_sub(1),
                _ => {}
            }
        }
        idx += 1;
        if paren_depth == 0 && code.trim_end().ends_with(':') {
            break;
        }
    }

    let mut last_body_line = idx.max(start_line);
    while idx < lines.len() {
        let trimmed = lines[idx].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            idx += 1;
            continue;
        }
        if leading_indent(lines[idx]) <= base_indent {
            break;
        }
        last_body_line = idx + 1;
        idx += 1;
    }
    Some(last_body_line.max(start_line))
}

fn leading_indent(line: &str) -> usize {
    line.chars()
        .take_while(|ch| matches!(ch, ' ' | '\t'))
        .map(|ch| if ch == '\t' { 4 } else { 1 })
        .sum()
}

struct BraceScanState {
    depth: usize,
    saw_open: bool,
    is_rust: bool,
}

enum LineBraceResult {
    Continue,
    Ended,
}

fn infer_brace_block_end(lines: &[&str], start_line: usize, is_rust: bool) -> Option<usize> {
    let mut in_block_comment = false;
    let mut state = BraceScanState {
        depth: 0,
        saw_open: false,
        is_rust,
    };

    for (idx, raw) in lines.iter().enumerate().skip(start_line - 1) {
        let code = strip_comments_with_state(raw, is_rust, &mut in_block_comment);
        if matches!(
            scan_brace_line(&code, idx > start_line, &mut state),
            LineBraceResult::Ended
        ) {
            return Some(idx + 1);
        }
        if !state.saw_open && idx >= start_line + 12 {
            return None;
        }
    }
    state.saw_open.then_some(lines.len())
}

fn scan_brace_line(code: &str, past_header: bool, state: &mut BraceScanState) -> LineBraceResult {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let chars: Vec<char> = code.chars().collect();
    for (pos, &ch) in chars.iter().enumerate() {
        if step_quote(&chars, pos, state.is_rust, &mut quote, &mut escaped) {
            continue;
        }
        match ch {
            '{' => {
                state.depth += 1;
                state.saw_open = true;
            }
            '}' => {
                state.depth = state.depth.saturating_sub(1);
                if state.saw_open && state.depth == 0 {
                    return LineBraceResult::Ended;
                }
            }
            ';' if !state.saw_open && past_header => return LineBraceResult::Ended,
            _ => {}
        }
    }
    LineBraceResult::Continue
}

fn step_quote(
    chars: &[char],
    pos: usize,
    is_rust: bool,
    quote: &mut Option<char>,
    escaped: &mut bool,
) -> bool {
    let ch = chars[pos];
    if let Some(q) = *quote {
        if *escaped {
            *escaped = false;
        } else if ch == '\\' {
            *escaped = true;
        } else if ch == q {
            *quote = None;
        }
        return true;
    }
    if matches!(ch, '"' | '`') {
        *quote = Some(ch);
        return true;
    }
    if ch == '\'' {
        let tail: String = chars[pos..].iter().collect();
        if !is_rust || looks_like_rust_char_literal(&tail) {
            *quote = Some('\'');
            return true;
        }
    }
    false
}

fn infer_lean_block_end(lines: &[&str], start_line: usize) -> Option<usize> {
    let header_idx = start_line - 1;
    let base_indent = leading_indent(lines[header_idx]);
    let mut last_body_line = start_line;
    for (idx, line) in lines.iter().enumerate().skip(start_line) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("--") {
            continue;
        }
        if leading_indent(line) <= base_indent {
            break;
        }
        last_body_line = idx + 1;
    }
    Some(last_body_line)
}

fn infer_ruby_block_end(lines: &[&str], start_line: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut started = false;
    for (idx, raw) in lines.iter().enumerate().skip(start_line - 1) {
        let code = strip_comments_with_state(raw, false, &mut false);
        let trimmed = code.trim();
        let opens = [
            "def ", "class ", "module ", "if ", "unless ", "case ", "begin",
        ]
        .iter()
        .any(|kw| trimmed.starts_with(kw))
            || trimmed.ends_with(" do")
            || trimmed.contains(" do |");
        if opens {
            depth += 1;
            started = true;
        }
        if trimmed == "end" || trimmed.starts_with("end ") {
            depth = depth.saturating_sub(1);
            if started && depth == 0 {
                return Some(idx + 1);
            }
        }
    }
    None
}
