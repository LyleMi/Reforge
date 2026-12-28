use crate::detectors::facts::context::{
    FileContext, contains_bounded_token, first_quoted_literal, is_outside_quotes, quoted_literals,
    strip_code_line_literals_and_comments_for_family,
};
use crate::lang::{LanguageFamily, adapter_for_path};

use super::CliFlagDecl;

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

pub(super) fn extract_file_surfaces(ctx: &FileContext<'_>, cli_flags: &mut Vec<CliFlagDecl>) {
    extract_cli_flags(ctx, cli_flags);
}

fn extract_cli_flags(ctx: &FileContext<'_>, out: &mut Vec<CliFlagDecl>) {
    let family = adapter_for_path(&ctx.source.path).map(|adapter| adapter.family);
    match family {
        Some(LanguageFamily::Rust) => extract_rust_clap_flags(ctx, out),
        Some(LanguageFamily::Go) => extract_go_cli_flags(ctx, out),
        Some(LanguageFamily::Python | LanguageFamily::JavaScriptTypeScript) => {
            for (index, line) in ctx.lines.iter().enumerate() {
                if let Some(decl) =
                    parse_script_cli_flag_line(line.trim(), family, ctx.path, index + 1)
                {
                    out.push(decl);
                }
            }
        }
        _ => {}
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
            if let Some(decl) =
                parse_rust_clap_derive_flag(ctx.path, lines, index, end_idx, &attr_text)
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
    let raw_name =
        explicit_long.or_else(|| field_name.as_ref().map(|name| name.replace('_', "-")))?;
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

pub(super) fn strip_rust_visibility(line: &str) -> &str {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed.strip_prefix("pub(")
        && let Some((_, after)) = rest.split_once(')')
    {
        return after.trim_start();
    }
    trimmed
        .strip_prefix("pub ")
        .map_or(trimmed, str::trim_start)
}

fn parse_rust_clap_builder_flag(trimmed: &str, path: &str, line_no: usize) -> Option<CliFlagDecl> {
    let code =
        strip_code_line_literals_and_comments_for_family(trimmed, Some(LanguageFamily::Rust));
    if !code.contains(".long(") {
        return None;
    }
    let pos = trimmed.find(".long(")?;
    if !is_outside_quotes(trimmed, pos) {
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
        if !is_outside_quotes(trimmed, pos) {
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

pub(super) fn is_field_ident(name: &str) -> bool {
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
