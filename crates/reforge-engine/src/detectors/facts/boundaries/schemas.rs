use crate::detectors::facts::context::{FileContext, leading_spaces};
use crate::lang::{LanguageFamily, adapter_for_path};

use super::BoundarySchema;
use super::surfaces::{is_field_ident, strip_rust_visibility};

const BOUNDARY_SCHEMA_SUFFIXES: &[&str] = &[
    "Request", "Payload", "Body", "Input", "Command", "Create", "Update", "Confirm", "Params",
];

pub(super) fn extract_boundary_schemas(ctx: &FileContext<'_>, out: &mut Vec<BoundarySchema>) {
    let family = adapter_for_path(&ctx.source.path).map(|adapter| adapter.family);
    if !matches!(
        family,
        Some(
            LanguageFamily::Python
                | LanguageFamily::JavaScriptTypeScript
                | LanguageFamily::Rust
                | LanguageFamily::Go
        )
    ) {
        return;
    }
    let lines = &ctx.lines;
    let path = ctx.path;
    let mut index = 0;
    while index < lines.len() {
        if let Some((name, is_braced, header_end)) = parse_boundary_schema_header(lines, index) {
            let line_num = index + 1;
            let (fields, next_idx) = if is_braced {
                extract_braced_schema_fields(lines, header_end)
            } else {
                extract_python_class_fields(lines, index, header_end)
            };
            if fields.len() >= 2 {
                out.push(BoundarySchema {
                    path: path.to_string(),
                    line: line_num,
                    name,
                    fields,
                });
            }
            index = next_idx.max(index + 1);
        } else {
            index += 1;
        }
    }
}

fn parse_boundary_schema_header(lines: &[&str], start_idx: usize) -> Option<(String, bool, usize)> {
    let trimmed = lines[start_idx].trim();
    if let Some(rest) = trimmed.strip_prefix("class ") {
        let name = rest.split(['(', ':', ' ']).next()?.trim();
        let header_end = find_header_delimiter_line(lines, start_idx, ':', Some(';'))?;
        let combined = lines[start_idx..=header_end].join(" ");
        let is_pydantic = combined.contains("BaseModel");
        if !name.is_empty()
            && (is_pydantic || BOUNDARY_SCHEMA_SUFFIXES.iter().any(|s| name.ends_with(s)))
        {
            return Some((name.to_string(), false, header_end));
        }
    }
    let clean = strip_schema_visibility(trimmed);
    for prefix in ["interface ", "struct "] {
        if let Some(rest) = clean.strip_prefix(prefix) {
            let name = rest.split(['{', '<', ' ', '(']).next()?.trim();
            if !name.is_empty() && BOUNDARY_SCHEMA_SUFFIXES.iter().any(|s| name.ends_with(s)) {
                let brace_line = find_header_delimiter_line(lines, start_idx, '{', Some(';'))?;
                return Some((name.to_string(), true, brace_line));
            }
        }
    }
    None
}

fn strip_schema_visibility(trimmed: &str) -> &str {
    let without_export = trimmed
        .strip_prefix("export default ")
        .or_else(|| trimmed.strip_prefix("export "))
        .unwrap_or(trimmed)
        .trim_start();
    strip_rust_visibility(without_export)
}

fn find_header_delimiter_line(
    lines: &[&str],
    start_idx: usize,
    delimiter: char,
    abort_char: Option<char>,
) -> Option<usize> {
    for (offset, line) in lines[start_idx..].iter().enumerate().take(10) {
        let trimmed = line.trim();
        let delim_pos = trimmed.find(delimiter);
        let abort_pos = abort_char.and_then(|ch| trimmed.find(ch));
        if let Some(d_pos) = delim_pos {
            if abort_pos.is_none_or(|a_pos| d_pos < a_pos) {
                return Some(start_idx + offset);
            }
            return None;
        }
        if abort_pos.is_some() {
            return None;
        }
    }
    None
}

fn extract_python_class_fields(
    lines: &[&str],
    class_idx: usize,
    header_end_idx: usize,
) -> (Vec<(String, usize)>, usize) {
    let base_indent = leading_spaces(lines[class_idx]);
    let mut field_indent: Option<usize> = None;
    let mut fields = Vec::new();
    let mut idx = header_end_idx + 1;
    let mut in_docstring: Option<char> = None;

    while idx < lines.len() {
        let trimmed = lines[idx].trim();
        if crate::detectors::facts::advance_triple_quote_line(
            trimmed,
            Some(LanguageFamily::Python),
            &mut in_docstring,
        ) {
            idx += 1;
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            idx += 1;
            continue;
        }
        let indent = leading_spaces(lines[idx]);
        if indent <= base_indent {
            break;
        }
        let target_indent = *field_indent.get_or_insert(indent);
        if indent == target_indent
            && let Some(field) = parse_python_field_line(trimmed)
        {
            fields.push((field, idx + 1));
        }
        idx += 1;
    }
    (fields, idx)
}

fn parse_python_field_line(trimmed: &str) -> Option<String> {
    if trimmed.starts_with("def ")
        || trimmed.starts_with("async def ")
        || trimmed.starts_with('@')
        || trimmed.starts_with("class ")
        || trimmed.starts_with("model_config")
    {
        return None;
    }
    let (lhs, _) = trimmed.split_once(':')?;
    let name = lhs.trim();
    is_field_ident(name).then(|| name.to_string())
}

fn extract_braced_schema_fields(lines: &[&str], start_idx: usize) -> (Vec<(String, usize)>, usize) {
    let mut fields = Vec::new();
    let header = lines[start_idx];
    let Some(open) = header.find('{') else {
        return (fields, start_idx + 1);
    };
    let after_open = &header[open + 1..];
    let (segment, mut depth, closed) = scan_braces_until_close(after_open, 1);
    collect_braced_fields_from_segment(segment, start_idx + 1, &mut fields);
    if closed {
        return (fields, start_idx + 1);
    }
    let mut idx = start_idx + 1;
    while idx < lines.len() {
        let started_at_top = depth == 1;
        let (content, next_depth, line_closed) = scan_braces_until_close(lines[idx], depth);
        depth = next_depth;
        if started_at_top {
            collect_braced_fields_from_segment(content, idx + 1, &mut fields);
        }
        idx += 1;
        if line_closed {
            break;
        }
    }
    (fields, idx)
}

fn scan_braces_until_close(segment: &str, mut depth: isize) -> (&str, isize, bool) {
    for (pos, ch) in segment.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return (&segment[..pos], depth, true);
                }
            }
            _ => {}
        }
    }
    (segment, depth, false)
}

fn collect_braced_fields_from_segment(
    segment: &str,
    line_no: usize,
    fields: &mut Vec<(String, usize)>,
) {
    for raw in segment.split([';', ',']) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let clean = strip_rust_visibility(trimmed);
        let clean = clean.strip_prefix("readonly ").unwrap_or(clean);
        let Some((lhs, _)) = clean.split_once(':') else {
            continue;
        };
        let name = lhs.trim().trim_end_matches('?');
        if is_field_ident(name) {
            fields.push((name.to_string(), line_no));
        }
    }
}
