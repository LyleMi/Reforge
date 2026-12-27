use crate::detectors::facts::resources::{first_quoted_literal, quoted_literals};
use crate::detectors::facts::{
    FileContext, contains_bounded_token, leading_spaces,
    strip_code_line_literals_and_comments_for_family,
};
use crate::lang::{LanguageFamily, adapter_for_path};

use super::{BoundarySchema, CliFlagDecl};

const BOUNDARY_SCHEMA_SUFFIXES: &[&str] = &[
    "Request", "Payload", "Body", "Input", "Command", "Create", "Update", "Confirm", "Params",
];

const GO_FLAG_CONSTRUCTORS: &[&str] = &[
    "StringVarP(",
    "StringVar(",
    "StringSliceVarP(",
    "StringSliceVar(",
    "StringArrayVarP(",
    "StringArrayVar(",
    "StringP(",
    "String(",
    "StringSliceP(",
    "StringSlice(",
    "StringArrayP(",
    "StringArray(",
    "BoolVarP(",
    "BoolVar(",
    "BoolP(",
    "Bool(",
    "IntVarP(",
    "IntVar(",
    "Int64VarP(",
    "Int64Var(",
    "IntP(",
    "Int(",
    "Int64P(",
    "Int64(",
    "IntSliceVarP(",
    "IntSliceVar(",
    "IntSliceP(",
    "IntSlice(",
    "UintVarP(",
    "UintVar(",
    "Uint64VarP(",
    "Uint64Var(",
    "UintP(",
    "Uint(",
    "Uint64P(",
    "Uint64(",
    "Float64VarP(",
    "Float64Var(",
    "Float64P(",
    "Float64(",
    "DurationVarP(",
    "DurationVar(",
    "DurationP(",
    "Duration(",
    "CountVarP(",
    "CountVar(",
    "CountP(",
    "Count(",
    "TextVar(",
    "Func(",
    "VarP(",
    "Var(",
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
    let family = adapter_for_path(&ctx.source.path).map(|adapter| adapter.family);
    match family {
        Some(LanguageFamily::Rust) => extract_rust_clap_flags(ctx, out),
        Some(LanguageFamily::Go) => extract_go_cli_flags(ctx, out),
        _ => {
            for (index, line) in ctx.lines.iter().enumerate() {
                if let Some(decl) = parse_script_cli_flag_line(line.trim(), family, ctx.path, index + 1)
                {
                    out.push(decl);
                }
            }
        }
    }
}

fn parse_script_cli_flag_line(
    trimmed: &str,
    family: Option<LanguageFamily>,
    path: &str,
    line_no: usize,
) -> Option<CliFlagDecl> {
    if trimmed.starts_with(['#', '/', '*']) {
        return None;
    }
    let code = strip_code_line_literals_and_comments_for_family(trimmed, family);
    if !(code.contains("add_argument(") || code.contains(".option(")) {
        return None;
    }
    let dest_override = trimmed
        .find("dest=")
        .and_then(|pos| first_quoted_literal(&trimmed[pos + 5..]));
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
            declaration_hits: 0,
        });
    }
    None
}

fn extract_rust_clap_flags(ctx: &FileContext<'_>, out: &mut Vec<CliFlagDecl>) {
    let lines = &ctx.lines;
    let mut index = 0;
    while index < lines.len() {
        let trimmed = lines[index].trim();
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
            index += 1;
            continue;
        }
        if let Some((attr_text, end_idx)) = collect_rust_clap_arg_attribute(lines, index) {
            if let Some(decl) = parse_rust_clap_derive_flag(ctx.path, lines, index, end_idx, &attr_text)
            {
                out.push(decl);
            }
            index = end_idx + 1;
            continue;
        }
        if let Some(decl) = parse_rust_clap_builder_flag(trimmed, ctx.path, index + 1) {
            out.push(decl);
        }
        index += 1;
    }
}

fn collect_rust_clap_arg_attribute(lines: &[&str], start_idx: usize) -> Option<(String, usize)> {
    let first = lines[start_idx].trim();
    if !(first.starts_with("#[arg(")
        || first.starts_with("#[clap(")
        || first.starts_with("#[structopt("))
    {
        return None;
    }
    let mut depth = 0isize;
    let mut combined = String::new();
    for (offset, line) in lines[start_idx..].iter().enumerate().take(12) {
        let piece = line.trim();
        if !combined.is_empty() {
            combined.push(' ');
        }
        combined.push_str(piece);
        for ch in piece.chars() {
            match ch {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
        }
        if depth <= 0 {
            return Some((combined, start_idx + offset));
        }
    }
    Some((combined, start_idx))
}

fn parse_rust_clap_derive_flag(
    path: &str,
    lines: &[&str],
    attr_start: usize,
    attr_end: usize,
    attr_text: &str,
) -> Option<CliFlagDecl> {
    let inner = attr_text
        .split_once('(')
        .and_then(|(_, rest)| rest.rsplit_once(')').map(|(body, _)| body))?;
    if !contains_bounded_token(inner, "long", false) {
        return None;
    }

    let explicit_long = extract_clap_long_value(inner);
    let field_name = find_next_rust_struct_field(lines, attr_end + 1);
    let raw_name = explicit_long.or_else(|| field_name.as_ref().map(|name| name.replace('_', "-")))?;
    let valid_name = validate_flag_name(&raw_name)?;
    let (canonical_ident, declaration_hits) = match field_name {
        Some(field) => (field, 1),
        None => (valid_name.replace('-', "_"), 0),
    };

    Some(CliFlagDecl {
        path: path.to_string(),
        line: attr_start + 1,
        raw_flag: format!("--{valid_name}"),
        canonical_ident,
        declaration_hits,
    })
}

fn extract_clap_long_value(inner: &str) -> Option<String> {
    for (idx, _) in inner.match_indices("long") {
        let before_ok = idx == 0
            || !(inner.as_bytes()[idx - 1].is_ascii_alphanumeric()
                || inner.as_bytes()[idx - 1] == b'_');
        if !before_ok {
            continue;
        }
        let after = inner[idx + "long".len()..].trim_start();
        if let Some(rhs) = after.strip_prefix('=') {
            return first_quoted_literal(rhs);
        }
    }
    None
}

fn find_next_rust_struct_field(lines: &[&str], start_idx: usize) -> Option<String> {
    for line in lines.get(start_idx..)?.iter().take(10) {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("//")
            || trimmed.starts_with('#')
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
        {
            continue;
        }
        let without_vis = strip_rust_visibility(trimmed);
        let (lhs, _) = without_vis.split_once(':')?;
        let candidate = lhs.trim().trim_start_matches("r#");
        if is_field_ident(candidate) {
            return Some(candidate.to_string());
        }
        return None;
    }
    None
}

fn strip_rust_visibility(line: &str) -> &str {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed.strip_prefix("pub(") {
        if let Some((_, after)) = rest.split_once(')') {
            return after.trim_start();
        }
    }
    trimmed.strip_prefix("pub ").map_or(trimmed, str::trim_start)
}

fn parse_rust_clap_builder_flag(trimmed: &str, path: &str, line_no: usize) -> Option<CliFlagDecl> {
    let code =
        strip_code_line_literals_and_comments_for_family(trimmed, Some(LanguageFamily::Rust));
    if !code.contains(".long(") {
        return None;
    }
    let pos = trimmed.find(".long(")?;
    if !crate::detectors::facts::is_outside_quotes(trimmed, pos) {
        return None;
    }
    let literal = first_quoted_literal(&trimmed[pos + ".long(".len()..])?;
    let valid_name = validate_flag_name(literal.trim_start_matches("--"))?;
    Some(CliFlagDecl {
        path: path.to_string(),
        line: line_no,
        raw_flag: format!("--{valid_name}"),
        canonical_ident: valid_name.replace('-', "_"),
        declaration_hits: 0,
    })
}

fn extract_go_cli_flags(ctx: &FileContext<'_>, out: &mut Vec<CliFlagDecl>) {
    for (index, line) in ctx.lines.iter().enumerate() {
        if let Some(decl) = parse_go_cli_flag_line(line.trim(), ctx.path, index + 1) {
            out.push(decl);
        }
    }
}

fn parse_go_cli_flag_line(trimmed: &str, path: &str, line_no: usize) -> Option<CliFlagDecl> {
    if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with("/*") {
        return None;
    }
    let code = strip_code_line_literals_and_comments_for_family(trimmed, Some(LanguageFamily::Go));
    let has_flag_receiver = code.contains("flag.")
        || code.contains("pflag.")
        || code.contains("flags.")
        || code.contains("Flags().")
        || code.contains("PersistentFlags().")
        || code.contains("FlagSet");
    if !has_flag_receiver {
        return None;
    }

    for ctor in GO_FLAG_CONSTRUCTORS {
        let needle = format!(".{ctor}");
        let Some(pos) = trimmed.find(&needle) else {
            continue;
        };
        if !crate::detectors::facts::is_outside_quotes(trimmed, pos) {
            continue;
        }
        let after = &trimmed[pos + needle.len()..];
        let literal = first_quoted_literal(after)?;
        let valid_name = validate_flag_name(literal.trim_start_matches("--"))?;
        let is_var_ctor = ctor.contains("Var");
        let bound_ident = if is_var_ctor {
            extract_go_var_target_ident(after)
        } else {
            extract_go_lhs_ident(trimmed)
        };
        let (canonical_ident, declaration_hits) = match bound_ident {
            Some(ident) => (ident, 1),
            None => (valid_name.replace('-', "_"), 0),
        };
        return Some(CliFlagDecl {
            path: path.to_string(),
            line: line_no,
            raw_flag: format!("--{valid_name}"),
            canonical_ident,
            declaration_hits,
        });
    }
    None
}

fn extract_go_var_target_ident(after_open_paren: &str) -> Option<String> {
    let first_arg = after_open_paren.split(',').next()?.trim();
    let target = first_arg.strip_prefix('&')?.trim();
    let ident = target.rsplit('.').next()?.trim();
    (ident.len() >= 2
        && ident
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        && ident
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_'))
    .then(|| ident.to_string())
}

fn extract_go_lhs_ident(trimmed: &str) -> Option<String> {
    let lhs = trimmed
        .split_once(":=")
        .or_else(|| trimmed.split_once('='))?
        .0
        .trim();
    let ident = lhs.strip_prefix("var ").unwrap_or(lhs).trim();
    (ident.len() >= 2
        && ident
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        && ident
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_'))
    .then(|| ident.to_string())
}

fn parse_long_flag_name(literal: &str) -> Option<&str> {
    let flag_body = literal.strip_prefix("--")?;
    let name_only = flag_body.split([' ', '=', '<', '[']).next()?.trim();
    validate_flag_name(name_only)
}

fn validate_flag_name(name_only: &str) -> Option<&str> {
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
