use std::collections::BTreeSet;

use super::{BoundaryEntry, HttpMethod};
use crate::detectors::facts::FileContext;
use crate::detectors::facts::resources::quoted_literals;

pub(super) fn extract_js_ts_routes(ctx: &FileContext<'_>, entries: &mut Vec<BoundaryEntry>) {
    for index in 0..ctx.lines.len() {
        if let Some(entry) = parse_js_ts_route_line(&ctx.lines, ctx.path, index) {
            entries.push(entry);
        }
    }
}

fn parse_js_ts_route_line(lines: &[&str], path: &str, index: usize) -> Option<BoundaryEntry> {
    let trimmed = lines[index].trim();
    if trimmed.starts_with(['/', '*']) {
        return None;
    }
    let (method, _) = match_js_route_prefix(trimmed)?;
    let end_line = find_js_call_end_line(lines, index);
    let header_end = end_line.min(index + 6);
    let header_joined = lines[index..header_end].join(" ");
    let (_, tail) = match_js_route_prefix(header_joined.trim())?;
    let route = quoted_literals(tail).into_iter().next().unwrap_or_default();
    let guards = extract_js_middleware_guards(tail);
    Some(BoundaryEntry {
        path: path.to_string(),
        line: index + 1,
        end_line,
        method,
        route_path: route.clone(),
        handler_name: format!("{} {}", method.as_str(), route),
        guards,
        has_db_write: false,
        has_file_write: false,
        has_write_call: false,
        write_lines: Vec::new(),
        request_bindings: Vec::new(),
    })
}

fn find_js_call_end_line(lines: &[&str], start_idx: usize) -> usize {
    let mut paren_depth = 0isize;
    let mut brace_depth = 0isize;
    let mut saw_open = false;
    for (offset, line) in lines[start_idx..].iter().enumerate().take(120) {
        let code = crate::detectors::facts::strip_code_line_literals_and_comments_for_family(
            line,
            Some(crate::lang::LanguageFamily::JavaScriptTypeScript),
        );
        for ch in code.chars() {
            match ch {
                '(' => {
                    paren_depth += 1;
                    saw_open = true;
                }
                ')' => paren_depth -= 1,
                '{' => brace_depth += 1,
                '}' => brace_depth -= 1,
                _ => {}
            }
        }
        if saw_open && paren_depth <= 0 && brace_depth <= 0 {
            return start_idx + offset + 1;
        }
    }
    (start_idx + 1).min(lines.len())
}

fn match_js_route_prefix(trimmed: &str) -> Option<(HttpMethod, &str)> {
    for (needle, method) in [
        ("router.get(", HttpMethod::Get),
        ("router.post(", HttpMethod::Post),
        ("router.put(", HttpMethod::Put),
        ("router.patch(", HttpMethod::Patch),
        ("router.delete(", HttpMethod::Delete),
        ("app.get(", HttpMethod::Get),
        ("app.post(", HttpMethod::Post),
        ("app.put(", HttpMethod::Put),
        ("app.patch(", HttpMethod::Patch),
        ("app.delete(", HttpMethod::Delete),
    ] {
        if let Some(pos) = trimmed.find(needle) {
            return Some((method, &trimmed[pos + needle.len()..]));
        }
    }
    None
}

fn extract_js_middleware_guards(tail: &str) -> BTreeSet<String> {
    let args = split_top_level_args(tail);
    args.iter()
        .skip(1)
        .take(args.len().saturating_sub(2))
        .filter_map(|arg| parse_js_middleware_name(arg))
        .collect()
}

#[derive(Default)]
struct ArgSplitter {
    args: Vec<String>,
    current: String,
    depth: isize,
    quote: Option<char>,
    escaped: bool,
}

impl ArgSplitter {
    fn feed(&mut self, ch: char) -> bool {
        if let Some(active) = self.quote {
            self.consume_quoted(ch, active);
            return true;
        }
        self.consume_code(ch)
    }

    fn consume_quoted(&mut self, ch: char, active: char) {
        self.current.push(ch);
        if self.escaped {
            self.escaped = false;
        } else if ch == '\\' {
            self.escaped = true;
        } else if ch == active {
            self.quote = None;
        }
    }

    fn consume_code(&mut self, ch: char) -> bool {
        match ch {
            '"' | '\'' | '`' => {
                self.quote = Some(ch);
                self.current.push(ch);
            }
            '(' | '[' | '{' => {
                self.depth += 1;
                self.current.push(ch);
            }
            ')' if self.depth == 0 => return false,
            ')' | ']' | '}' => {
                self.depth -= 1;
                self.current.push(ch);
            }
            ',' if self.depth == 0 => self.args.push(std::mem::take(&mut self.current)),
            _ => self.current.push(ch),
        }
        true
    }

    fn finish(mut self) -> Vec<String> {
        if !self.current.trim().is_empty() {
            self.args.push(self.current);
        }
        self.args
    }
}

fn split_top_level_args(tail: &str) -> Vec<String> {
    let mut splitter = ArgSplitter::default();
    for ch in tail.chars() {
        if !splitter.feed(ch) {
            break;
        }
    }
    splitter.finish()
}

fn parse_js_middleware_name(arg: &str) -> Option<String> {
    let trimmed = arg.trim();
    if trimmed.contains("=>")
        || trimmed.starts_with("async ")
        || trimmed.starts_with("function")
        || trimmed.starts_with('(')
    {
        return None;
    }
    let mw = trimmed.split('(').next()?.trim();
    let valid = !mw.is_empty()
        && !matches!(mw, "async" | "function" | "req" | "res" | "next")
        && mw
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.'));
    valid.then(|| mw.to_string())
}
