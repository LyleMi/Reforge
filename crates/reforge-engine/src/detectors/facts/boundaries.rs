use std::collections::{BTreeMap, BTreeSet};

use crate::lang::{LanguageFamily, adapter_for_path};

mod js_routes;
mod surfaces;

use super::FileContext;
use super::resources::{AccessMode, ResourceAccess, ResourceKind, quoted_literals};

const GUARD_CALL_PREFIXES: &[&str] = &[
    "require_",
    "authorize",
    "verify_",
    "check_",
    "enforce_",
    "ensure_",
    "assert_",
    "authenticate",
    "policy.",
    "guard",
    "validate_",
];

const WRITE_CALL_PREFIXES: &[&str] = &[
    "create_", "update_", "delete_", "insert_", "write_", "save_", "record_", "approve_",
    "release_", "cancel_", "submit_", "commit",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }

    pub(crate) const fn is_write(self) -> bool {
        !matches!(self, Self::Get)
    }
}

const PUBLIC_ROUTE_EXEMPT_TOKENS: &[&str] = &[
    "login",
    "signin",
    "signup",
    "register",
    "bootstrap",
    "health",
    "healthz",
    "ready",
    "readyz",
    "metrics",
    "public",
    "webhook",
    "callback",
    "password-reset",
    "reset-password",
    "invitations/accept",
    "oauth",
    "oidc",
    "session",
];

pub(crate) fn is_public_exempt_route(route_path: &str) -> bool {
    let lower = route_path.to_ascii_lowercase();
    let segments = lower
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    PUBLIC_ROUTE_EXEMPT_TOKENS.iter().any(|token| {
        let token_segments = token.split('/').collect::<Vec<_>>();
        if token_segments.len() > 1 {
            return segments
                .windows(token_segments.len())
                .any(|window| window == token_segments.as_slice());
        }
        segments.contains(token)
    })
}

#[derive(Debug, Clone)]
pub(crate) struct BoundaryEntry {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) end_line: usize,
    pub(crate) method: HttpMethod,
    pub(crate) route_path: String,
    pub(crate) handler_name: String,
    pub(crate) guards: BTreeSet<String>,
    pub(crate) has_db_write: bool,
    pub(crate) has_file_write: bool,
    pub(crate) has_write_call: bool,
    pub(crate) write_lines: Vec<usize>,
    pub(crate) request_bindings: Vec<(String, String)>,
}

impl BoundaryEntry {
    pub(crate) fn has_any_write(&self) -> bool {
        self.has_db_write || self.has_file_write
    }

    pub(crate) fn span_lines(&self) -> usize {
        self.end_line.saturating_sub(self.line) + 1
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CliFlagDecl {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) raw_flag: String,
    pub(crate) canonical_ident: String,
}

#[derive(Debug, Clone)]
pub(crate) struct BoundarySchema {
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) name: String,
    pub(crate) fields: Vec<(String, usize)>,
}

pub(crate) fn extract_file_boundaries(
    ctx: &FileContext<'_>,
    entries: &mut Vec<BoundaryEntry>,
    cli_flags: &mut Vec<CliFlagDecl>,
    schemas: &mut Vec<BoundarySchema>,
) {
    let family = adapter_for_path(&ctx.source.path).map(|adapter| adapter.family);
    match family {
        Some(LanguageFamily::Python) => {
            extract_python_routes(ctx, entries);
        }
        Some(LanguageFamily::JavaScriptTypeScript) => {
            js_routes::extract_js_ts_routes(ctx, entries);
        }
        _ => {}
    }
    surfaces::extract_file_surfaces(ctx, cli_flags, schemas);
}

fn extract_python_routes(ctx: &FileContext<'_>, entries: &mut Vec<BoundaryEntry>) {
    let lines = &ctx.lines;
    let path = ctx.path;
    let mut index = 0;
    while index < lines.len() {
        let Some((method, route_path, dec_end)) = parse_python_route_decorator_block(lines, index)
        else {
            index += 1;
            continue;
        };
        let decorator_line = index + 1;
        let def_idx = advance_past_python_decorators(lines, dec_end + 1);
        if def_idx >= lines.len() {
            break;
        }
        let Some((handler_name, sig_end)) = parse_python_def_signature(lines, def_idx) else {
            index = dec_end + 1;
            continue;
        };
        let end_line = find_python_block_end(lines, def_idx, sig_end);
        let decorator_text = lines[index..def_idx].join(" ");
        let sig_text = lines[def_idx..=sig_end].join(" ");
        let body_lines = &lines[sig_end + 1..end_line.min(lines.len())];
        let mut guards = extract_guards(&sig_text, body_lines);
        collect_decorator_guards(&lines[index..def_idx], &decorator_text, &mut guards);
        let has_write_call = body_has_write_call(body_lines);
        let request_bindings = extract_python_typed_params(&sig_text);

        entries.push(BoundaryEntry {
            path: path.to_string(),
            line: decorator_line,
            end_line,
            method,
            route_path,
            handler_name,
            guards,
            has_db_write: false,
            has_file_write: false,
            has_write_call,
            write_lines: Vec::new(),
            request_bindings,
        });
        index = end_line.max(def_idx + 1);
    }
}

fn parse_python_route_decorator_block(
    lines: &[&str],
    start_idx: usize,
) -> Option<(HttpMethod, String, usize)> {
    let first = lines[start_idx].trim();
    if !first.starts_with('@') {
        return None;
    }
    let end_idx = find_paren_close_line(lines, start_idx, 8);
    let combined = lines[start_idx..=end_idx].join(" ");
    let (method, route) = parse_python_route_decorator(combined.trim())?;
    Some((method, route, end_idx))
}

fn find_paren_close_line(lines: &[&str], start_idx: usize, max_lines: usize) -> usize {
    let mut depth = 0isize;
    let mut saw_open = false;
    for (offset, line) in lines[start_idx..].iter().enumerate().take(max_lines) {
        for ch in line.chars() {
            match ch {
                '(' => {
                    depth += 1;
                    saw_open = true;
                }
                ')' => depth -= 1,
                _ => {}
            }
        }
        if !saw_open || depth <= 0 {
            return start_idx + offset;
        }
    }
    start_idx
}

fn advance_past_python_decorators(lines: &[&str], mut cursor: usize) -> usize {
    while cursor < lines.len() {
        let trimmed = lines[cursor].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            cursor += 1;
            continue;
        }
        if trimmed.starts_with('@') {
            cursor = find_paren_close_line(lines, cursor, 8) + 1;
            continue;
        }
        break;
    }
    cursor
}

fn collect_decorator_guards(
    decorator_lines: &[&str],
    decorator_text: &str,
    guards: &mut BTreeSet<String>,
) {
    guards.extend(extract_depends_guards(decorator_text));
    for line in decorator_lines {
        let trimmed = line.trim();
        let Some(after_at) = trimmed.strip_prefix('@') else {
            continue;
        };
        let dec_name = after_at.split(['(', ' ']).next().unwrap_or("").trim();
        let lower = dec_name.to_ascii_lowercase();
        if lower.contains("auth")
            || lower.contains("login")
            || lower.contains("require")
            || lower.contains("guard")
            || lower.contains("csrf")
            || lower.contains("perm")
        {
            guards.insert(format!("@{dec_name}"));
        }
    }
}

fn parse_python_route_decorator(trimmed: &str) -> Option<(HttpMethod, String)> {
    if !trimmed.starts_with('@') {
        return None;
    }
    for (needle, method) in [
        (".get(", HttpMethod::Get),
        (".post(", HttpMethod::Post),
        (".put(", HttpMethod::Put),
        (".patch(", HttpMethod::Patch),
        (".delete(", HttpMethod::Delete),
    ] {
        if let Some(pos) = trimmed.find(needle) {
            let receiver = trimmed[1..pos].trim();
            if receiver.contains('(') || receiver.contains(' ') {
                continue;
            }
            let route = quoted_literals(&trimmed[pos + needle.len()..])
                .into_iter()
                .next()
                .unwrap_or_default();
            if route.starts_with('/') || route.is_empty() {
                return Some((method, route));
            }
        }
    }
    None
}

fn parse_python_def_signature(lines: &[&str], def_idx: usize) -> Option<(String, usize)> {
    let first = lines[def_idx].trim();
    let after_def = first
        .strip_prefix("async def ")
        .or_else(|| first.strip_prefix("def "))?;
    let name = after_def.split('(').next()?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let mut depth = 0isize;
    for (offset, line) in lines[def_idx..].iter().enumerate().take(25) {
        for ch in line.chars() {
            match ch {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
        }
        if depth <= 0 && line.contains(':') {
            return Some((name, def_idx + offset));
        }
    }
    Some((name, def_idx))
}

fn find_python_block_end(lines: &[&str], def_idx: usize, sig_end: usize) -> usize {
    let base_indent = leading_spaces(lines[def_idx]);
    let mut end = sig_end + 1;
    while end < lines.len() {
        let line = lines[end];
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') && leading_spaces(line) <= base_indent {
            break;
        }
        end += 1;
    }
    end
}

pub(super) fn leading_spaces(line: &str) -> usize {
    line.bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count()
}

fn extract_guards(sig_text: &str, body_lines: &[&str]) -> BTreeSet<String> {
    let mut guards = extract_depends_guards(sig_text);
    for line in body_lines {
        collect_line_guard_calls(line.trim(), &mut guards);
    }
    guards
}

fn extract_depends_guards(sig_text: &str) -> BTreeSet<String> {
    let mut guards = BTreeSet::new();
    let mut rest = sig_text;
    while let Some(pos) = rest.find("Depends(") {
        let after = &rest[pos + "Depends(".len()..];
        let callee = after.split([')', ',', ' ']).next().unwrap_or("").trim();
        if !callee.is_empty() {
            guards.insert(format!("Depends({callee})"));
        }
        rest = after;
    }
    guards
}

fn collect_line_guard_calls(trimmed: &str, guards: &mut BTreeSet<String>) {
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return;
    }
    let code = crate::detectors::facts::strip_code_line_literals_and_comments_for_family(
        trimmed,
        Some(LanguageFamily::Python),
    );
    for prefix in GUARD_CALL_PREFIXES {
        if let Some(ident) = find_call_ident(&code, prefix) {
            guards.insert(ident.to_string());
        }
    }
}

fn find_call_ident<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let bytes = line.as_bytes();
    for (pos, _) in line.match_indices(prefix) {
        let before_ok = pos == 0 || {
            let before = bytes[pos - 1];
            !(before.is_ascii_alphanumeric() || before == b'_')
        };
        if !before_ok {
            continue;
        }
        let tail = &line[pos..];
        let ident = tail.split(['(', ' ', ',', ':', ')']).next().unwrap_or("");
        if ident.len() >= prefix.len() && tail[ident.len()..].starts_with('(') {
            return Some(ident);
        }
    }
    None
}

fn body_has_write_call(body_lines: &[&str]) -> bool {
    body_lines.iter().any(|line| {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            return false;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("execute(")
            && [
                "insert into",
                "update ",
                "delete from",
                "replace into",
                "create table",
                "alter table",
                "drop table",
            ]
            .iter()
            .any(|keyword| lower.contains(keyword))
        {
            return true;
        }
        let code = crate::detectors::facts::strip_code_line_literals_and_comments_for_family(
            trimmed,
            Some(LanguageFamily::Python),
        );
        WRITE_CALL_PREFIXES
            .iter()
            .any(|prefix| write_call_prefix_matches(&code, prefix))
    })
}

fn write_call_prefix_matches(line: &str, prefix: &str) -> bool {
    let bytes = line.as_bytes();
    for (pos, _) in line.match_indices(prefix) {
        let before_ok = pos == 0 || {
            let before = bytes[pos - 1];
            !(before.is_ascii_alphanumeric() || before == b'_')
        };
        if !before_ok {
            continue;
        }
        let after = &line[pos + prefix.len()..];
        if prefix.ends_with('_') || after.starts_with('(') || after.is_empty() {
            return true;
        }
    }
    false
}

fn extract_python_typed_params(sig_text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(open) = sig_text.find('(') else {
        return out;
    };
    let Some(close) = sig_text.rfind(')') else {
        return out;
    };
    if close <= open {
        return out;
    }
    for param in sig_text[open + 1..close].split(',') {
        let Some((lhs, rhs)) = param.split_once(':') else {
            continue;
        };
        let var_name = lhs.trim().trim_start_matches('*');
        let type_name = rhs
            .split(['=', ' ', '|', '['])
            .find(|part| !part.is_empty())
            .unwrap_or("");
        if !var_name.is_empty()
            && !type_name.is_empty()
            && type_name
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_uppercase())
        {
            out.push((var_name.to_string(), type_name.to_string()));
        }
    }
    out
}

pub(crate) fn enrich_boundary_effects(entries: &mut [BoundaryEntry], resources: &[ResourceAccess]) {
    let mut by_path = BTreeMap::<&str, Vec<&ResourceAccess>>::new();
    for access in resources {
        by_path
            .entry(access.path.as_str())
            .or_default()
            .push(access);
    }
    for entry in entries {
        let Some(file_resources) = by_path.get(entry.path.as_str()) else {
            continue;
        };
        for access in file_resources {
            if access.line >= entry.line
                && access.line <= entry.end_line
                && access.access == AccessMode::Write
            {
                match access.kind {
                    ResourceKind::SqlTable => {
                        entry.has_db_write = true;
                        entry.write_lines.push(access.line);
                    }
                    ResourceKind::StateFile => {
                        entry.has_file_write = true;
                        entry.write_lines.push(access.line);
                    }
                    ResourceKind::EnvVar => {}
                }
            }
        }
    }
}
