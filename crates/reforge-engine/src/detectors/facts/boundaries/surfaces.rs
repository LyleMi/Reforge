use super::{BoundarySchema, CliFlagDecl, leading_spaces};
use crate::detectors::facts::FileContext;
use crate::detectors::facts::resources::quoted_literals;

const BOUNDARY_SCHEMA_SUFFIXES: &[&str] = &[
    "Request", "Payload", "Body", "Input", "Command", "Create", "Update", "Confirm", "Params",
];

pub(super) fn extract_file_surfaces(
    ctx: &FileContext<'_>,
    cli_flags: &mut Vec<CliFlagDecl>,
    schemas: &mut Vec<BoundarySchema>,
) {
    extract_cli_flags(ctx, cli_flags);
    extract_boundary_schemas(ctx, schemas);
}

fn extract_cli_flags(ctx: &FileContext<'_>, out: &mut Vec<CliFlagDecl>) {
    for (index, line) in ctx.lines.iter().enumerate() {
        if let Some(decl) = parse_cli_flag_line(line.trim(), ctx.path, index + 1) {
            out.push(decl);
        }
    }
}

fn parse_cli_flag_line(trimmed: &str, path: &str, line_no: usize) -> Option<CliFlagDecl> {
    if trimmed.starts_with(['#', '/', '*'])
        || !(trimmed.contains("add_argument(") || trimmed.contains(".option("))
    {
        return None;
    }
    let dest_override = trimmed
        .find("dest=")
        .and_then(|pos| quoted_literals(&trimmed[pos + 5..]).into_iter().next());
    for literal in quoted_literals(trimmed) {
        let Some(name_only) = parse_long_flag_name(&literal) else {
            continue;
        };
        let canonical = dest_override.unwrap_or_else(|| name_only.replace('-', "_"));
        return Some(CliFlagDecl {
            path: path.to_string(),
            line: line_no,
            raw_flag: format!("--{name_only}"),
            canonical_ident: canonical,
        });
    }
    None
}

fn parse_long_flag_name(literal: &str) -> Option<&str> {
    let flag_body = literal.strip_prefix("--")?;
    let name_only = flag_body.split([' ', '=', '<', '[']).next()?.trim();
    let valid = name_only.len() >= 3
        && !matches!(name_only, "help" | "version" | "verbose" | "quiet")
        && name_only
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        && name_only.chars().any(|ch| ch.is_ascii_alphabetic());
    valid.then_some(name_only)
}

fn extract_boundary_schemas(ctx: &FileContext<'_>, out: &mut Vec<BoundarySchema>) {
    let lines = &ctx.lines;
    let path = ctx.path;
    let mut index = 0;
    while index < lines.len() {
        let trimmed = lines[index].trim();
        if let Some((name, is_braced)) = parse_boundary_schema_header(trimmed) {
            let line_num = index + 1;
            let (fields, next_idx) = if is_braced {
                extract_braced_schema_fields(lines, index)
            } else {
                extract_python_class_fields(lines, index)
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

fn parse_boundary_schema_header(trimmed: &str) -> Option<(String, bool)> {
    if let Some(rest) = trimmed.strip_prefix("class ") {
        let name = rest.split(['(', ':']).next()?.trim();
        let is_pydantic = rest.contains("BaseModel");
        if is_pydantic || BOUNDARY_SCHEMA_SUFFIXES.iter().any(|s| name.ends_with(s)) {
            return Some((name.to_string(), false));
        }
    }
    let clean = trimmed
        .strip_prefix("export ")
        .or_else(|| trimmed.strip_prefix("pub "))
        .unwrap_or(trimmed);
    for prefix in ["interface ", "struct "] {
        if let Some(rest) = clean.strip_prefix(prefix) {
            let name = rest.split(['{', '<', ' ']).next()?.trim();
            if BOUNDARY_SCHEMA_SUFFIXES.iter().any(|s| name.ends_with(s)) && clean.contains('{') {
                return Some((name.to_string(), true));
            }
        }
    }
    None
}

fn extract_python_class_fields(lines: &[&str], class_idx: usize) -> (Vec<(String, usize)>, usize) {
    let base_indent = leading_spaces(lines[class_idx]);
    let mut fields = Vec::new();
    let mut idx = class_idx + 1;
    while idx < lines.len() {
        let trimmed = lines[idx].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            idx += 1;
            continue;
        }
        let indent = leading_spaces(lines[idx]);
        if indent <= base_indent {
            break;
        }
        if indent == base_indent + 4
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
    let (depth, close_on_header) = scan_header_braces(after_open);
    if let Some(close_pos) = close_on_header {
        collect_braced_fields_from_segment(&after_open[..close_pos], start_idx + 1, &mut fields);
        return (fields, start_idx + 1);
    }
    collect_braced_fields_from_segment(after_open, start_idx + 1, &mut fields);
    scan_braced_schema_body(lines, start_idx, depth, &mut fields)
}

fn scan_header_braces(after_open: &str) -> (isize, Option<usize>) {
    let mut depth = 1isize;
    for (pos, ch) in after_open.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return (depth, Some(pos));
                }
            }
            _ => {}
        }
    }
    (depth, None)
}

fn scan_braced_schema_body(
    lines: &[&str],
    start_idx: usize,
    initial_depth: isize,
    fields: &mut Vec<(String, usize)>,
) -> (Vec<(String, usize)>, usize) {
    let mut depth = initial_depth;
    let mut idx = start_idx + 1;
    while idx < lines.len() {
        let started_at_top = depth == 1;
        let (content, next_depth, closed) = scan_braced_line(lines[idx], depth);
        depth = next_depth;
        if started_at_top {
            collect_braced_fields_from_segment(&content, idx + 1, fields);
        }
        idx += 1;
        if closed {
            break;
        }
    }
    (std::mem::take(fields), idx)
}

fn scan_braced_line(line: &str, initial_depth: isize) -> (String, isize, bool) {
    let mut depth = initial_depth;
    let mut content = String::new();
    for ch in line.chars() {
        match ch {
            '{' => {
                depth += 1;
                content.push(ch);
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return (content, depth, true);
                }
                content.push(ch);
            }
            _ => content.push(ch),
        }
    }
    (content, depth, false)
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
        let clean = trimmed.strip_prefix("pub ").unwrap_or(trimmed);
        let Some((lhs, _)) = clean.split_once(':') else {
            continue;
        };
        let name = lhs.trim().trim_end_matches('?');
        if is_field_ident(name) {
            fields.push((name.to_string(), line_no));
        }
    }
}

fn is_field_ident(name: &str) -> bool {
    name.len() >= 2
        && !name.starts_with('_')
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        && name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase())
}
