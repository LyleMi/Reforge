use std::collections::BTreeSet;

use super::{BoundaryEntry, HttpMethod};
use crate::detectors::facts::context::{FileContext, first_quoted_literal};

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
    let route = first_quoted_literal(tail).unwrap_or_default();
    let guards = extract_js_middleware_guards(tail);
    let body_slice = &lines[index..end_line.min(lines.len())];
    let request_bindings = extract_js_ts_request_bindings(tail, body_slice);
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
        request_bindings,
    })
}

fn extract_js_ts_request_bindings(tail: &str, body_lines: &[&str]) -> Vec<(String, String)> {
    let mut bindings = Vec::new();
    // 1. Typed handler parameter annotations: `(req: Request, payload: CreateOrderRequest) => ...`
    if let Some(open) = tail.find('(')
        && let Some(close) = tail[open + 1..].find(')')
    {
        for param in tail[open + 1..open + 1 + close].split(',') {
            if let Some((var, ty)) = parse_ts_typed_binding(param) {
                bindings.push((var, ty));
            }
        }
    }
    // 2. Typed body bindings: `const payload: CreateOrderRequest = req.body;` or `const payload = req.body as CreateOrderRequest;`
    for line in body_lines {
        let trimmed = line.trim();
        let Some(rest) = trimmed
            .strip_prefix("const ")
            .or_else(|| trimmed.strip_prefix("let "))
            .or_else(|| trimmed.strip_prefix("var "))
        else {
            continue;
        };
        if let Some((lhs, rhs)) = rest.split_once('=') {
            if let Some((var, ty)) = parse_ts_typed_binding(lhs) {
                push_unique_binding(&mut bindings, var, ty);
            } else if let Some((_, as_ty)) = rhs.rsplit_once(" as ") {
                let var = lhs.trim();
                let ty = extract_upper_type_name(as_ty);
                if is_simple_js_ident(var)
                    && let Some(ty) = ty
                {
                    push_unique_binding(&mut bindings, var.to_string(), ty);
                }
            }
        }
    }
    bindings
}

fn push_unique_binding(bindings: &mut Vec<(String, String)>, var: String, ty: String) {
    if !bindings.iter().any(|(v, t)| v == &var && t == &ty) {
        bindings.push((var, ty));
    }
}

fn parse_ts_typed_binding(fragment: &str) -> Option<(String, String)> {
    let (lhs, rhs) = fragment.split_once(':')?;
    let var = lhs.trim().trim_end_matches('?').trim();
    if !is_simple_js_ident(var) {
        return None;
    }
    let ty = extract_upper_type_name(rhs)?;
    Some((var.to_string(), ty))
}

fn extract_upper_type_name(raw: &str) -> Option<String> {
    let ty = raw
        .trim()
        .split(['=', ' ', '|', '&', '<', '>', ';', ')', ','])
        .find(|part| !part.is_empty())?;
    (ty.chars().next().is_some_and(|ch| ch.is_ascii_uppercase())
        && ty
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'))
    .then(|| ty.to_string())
}

fn is_simple_js_ident(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || matches!(ch, '_' | '$'))
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$'))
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
