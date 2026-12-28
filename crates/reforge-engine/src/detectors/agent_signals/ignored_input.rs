use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::detectors::facts::{
    BoundaryEntry, BoundarySchema, WorkspaceFacts, contains_bounded_token, is_cli_flag_unused,
    strip_code_line_literals_and_comments,
};
use crate::detectors::similarity::SourceFile;
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::model::{DetectedEvidence, RelatedLocation, Rule};
use crate::scan::paths::relative_path;

pub(super) fn detect(
    root: &Path,
    sources: &[SourceFile],
    facts: &WorkspaceFacts,
) -> Vec<DetectedEvidence> {
    let mut detections = Vec::new();
    detect_unused_cli_flags(facts, &mut detections);
    detect_ignored_route_schema_fields(root, sources, facts, &mut detections);
    detections
}

fn detect_unused_cli_flags(facts: &WorkspaceFacts, out: &mut Vec<DetectedEvidence>) {
    let mut ordinals = BTreeMap::<(&str, &str), usize>::new();
    for flag in &facts.cli_flags {
        if is_cli_flag_unused(flag, &facts.identifier_counts) {
            let ord = ordinals
                .entry((flag.path.as_str(), flag.raw_flag.as_str()))
                .or_insert(0);
            *ord += 1;
            let ordinal = *ord;
            let discriminator = if ordinal == 1 {
                flag.canonical_ident.clone()
            } else {
                format!("{}#{ordinal}", flag.canonical_ident)
            };
            let entity_key = if ordinal == 1 {
                format!("cli_flag:{}:{}", flag.path, flag.raw_flag)
            } else {
                format!("cli_flag:{}:{}#{ordinal}", flag.path, flag.raw_flag)
            };
            out.push(DetectedEvidence::from(
                DetectedEvidenceInput::new(
                    Rule::IgnoredBoundaryInput,
                    flag.path.clone(),
                    Some(flag.line),
                    format!(
                        "CLI flag `{}` (`{}`) is declared but never referenced in source",
                        flag.raw_flag, flag.canonical_ident
                    ),
                    Vec::new(),
                )
                .with_related_locations(vec![RelatedLocation {
                    path: flag.path.clone(),
                    line: flag.line,
                    name: Some(flag.raw_flag.clone()),
                    entity_key: Some(entity_key),
                }])
                .with_symbol_subject(
                    "cli_flag",
                    &flag.raw_flag,
                    Some(discriminator),
                ),
            ));
        }
    }
}

fn detect_ignored_route_schema_fields(
    root: &Path,
    sources: &[SourceFile],
    facts: &WorkspaceFacts,
    out: &mut Vec<DetectedEvidence>,
) {
    let sources_by_path = sources
        .iter()
        .map(|source| {
            (
                relative_path(root, &source.display_path),
                source.source.as_ref(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut schemas_by_name = BTreeMap::<&str, Vec<&BoundarySchema>>::new();
    for schema in &facts.schemas {
        schemas_by_name
            .entry(schema.name.as_str())
            .or_default()
            .push(schema);
    }

    let mut ordinals = BTreeMap::<(&str, &str, &str, &str), usize>::new();
    for entry in &facts.boundaries {
        let Some(source_text) = sources_by_path.get(entry.path.as_str()) else {
            continue;
        };
        let lines = source_text.lines().collect::<Vec<_>>();
        let start = entry.line.saturating_sub(1).min(lines.len());
        let end = entry.end_line.min(lines.len());
        if start >= end {
            continue;
        }
        let body = lines[start..end].join("\n");

        for (param_name, schema_name) in &entry.request_bindings {
            let Some(schema) = resolve_schema(&schemas_by_name, &entry.path, schema_name) else {
                continue;
            };
            let check = HandlerSchemaCheck {
                entry,
                param_name,
                schema,
                body: &body,
            };
            check_handler_schema_usage(&check, &mut ordinals, out);
        }
    }
}

fn resolve_schema<'a>(
    by_name: &BTreeMap<&str, Vec<&'a BoundarySchema>>,
    entry_path: &str,
    schema_name: &str,
) -> Option<&'a BoundarySchema> {
    let candidates = by_name.get(schema_name)?;
    if let Some(same_file) = candidates.iter().find(|schema| schema.path == entry_path) {
        return Some(*same_file);
    }
    (candidates.len() == 1).then(|| candidates[0])
}

struct HandlerSchemaCheck<'a, 'b> {
    entry: &'a BoundaryEntry,
    param_name: &'b str,
    schema: &'a BoundarySchema,
    body: &'b str,
}

fn check_handler_schema_usage<'a>(
    check: &HandlerSchemaCheck<'a, '_>,
    ordinals: &mut BTreeMap<(&'a str, &'a str, &'a str, &'a str), usize>,
    out: &mut Vec<DetectedEvidence>,
) {
    let aliases = collect_binding_aliases(check.param_name, check.body);
    if aliases
        .iter()
        .any(|name| binding_is_forwarded_whole(name, check.body))
    {
        return;
    }
    let (destructured_fields, has_rest_destructure) =
        collect_destructured_fields(&aliases, check.body);
    if has_rest_destructure {
        return;
    }
    let mut used = Vec::new();
    let mut ignored = Vec::new();
    for (field, field_line) in &check.schema.fields {
        if destructured_fields.contains(field.as_str())
            || aliases
                .iter()
                .any(|name| handler_reads_field(check.body, name, field))
        {
            used.push(field.as_str());
        } else {
            ignored.push((field.as_str(), *field_line));
        }
    }
    if used.is_empty() || ignored.is_empty() {
        return;
    }
    let ord = ordinals
        .entry((
            check.entry.path.as_str(),
            check.entry.route_path.as_str(),
            check.entry.handler_name.as_str(),
            check.schema.name.as_str(),
        ))
        .or_insert(0);
    *ord += 1;
    out.push(build_ignored_schema_detection(check, &ignored, *ord));
}

fn build_ignored_schema_detection(
    check: &HandlerSchemaCheck<'_, '_>,
    ignored: &[(&str, usize)],
    ordinal: usize,
) -> DetectedEvidence {
    let entry = check.entry;
    let schema = check.schema;
    let ignored_names = ignored
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join(", ");
    let discriminator = if ordinal == 1 {
        format!("{}:{}", entry.route_path, schema.name)
    } else {
        format!("{}:{}#{ordinal}", entry.route_path, schema.name)
    };
    let mut related = vec![
        RelatedLocation {
            path: entry.path.clone(),
            line: entry.line,
            name: Some(entry.handler_name.clone()),
            entity_key: Some(format!(
                "route:{}:{}:{}",
                entry.path, entry.route_path, entry.handler_name
            )),
        },
        RelatedLocation {
            path: schema.path.clone(),
            line: schema.line,
            name: Some(schema.name.clone()),
            entity_key: Some(format!("schema:{}:{}", schema.path, schema.name)),
        },
    ];
    for (field_name, field_line) in ignored {
        related.push(RelatedLocation {
            path: schema.path.clone(),
            line: *field_line,
            name: Some(format!("{}.{field_name}", schema.name)),
            entity_key: Some(format!(
                "schema_field:{}:{}:{}",
                schema.path, schema.name, field_name
            )),
        });
    }

    DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::IgnoredBoundaryInput,
            entry.path.clone(),
            Some(entry.line),
            format!(
                "handler `{}` reads `{}` fields directly but ignores `{}` from `{}`",
                entry.handler_name, check.param_name, ignored_names, schema.name
            ),
            Vec::new(),
        )
        .with_related_locations(related)
        .with_symbol_subject("handler", &entry.handler_name, Some(discriminator)),
    )
}

fn collect_binding_aliases(param_name: &str, body: &str) -> Vec<String> {
    let mut aliases = vec![param_name.to_string()];
    let mut seen = BTreeSet::from([param_name.to_string()]);
    for _ in 0..2 {
        let mut added = Vec::new();
        for line in body.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') || trimmed.starts_with("//") {
                continue;
            }
            let code = strip_code_line_literals_and_comments(trimmed);
            if let Some((lhs_ident, rhs_ident)) = parse_simple_alias_assignment(&code)
                && seen.contains(rhs_ident)
                && !seen.contains(lhs_ident)
            {
                added.push(lhs_ident.to_string());
            }
        }
        if added.is_empty() {
            break;
        }
        for name in added {
            seen.insert(name.clone());
            aliases.push(name);
        }
    }
    aliases
}

fn parse_simple_alias_assignment(code: &str) -> Option<(&str, &str)> {
    let trimmed = code.trim().trim_end_matches(';').trim();
    let without_kw = trimmed
        .strip_prefix("const ")
        .or_else(|| trimmed.strip_prefix("let mut "))
        .or_else(|| trimmed.strip_prefix("let "))
        .or_else(|| trimmed.strip_prefix("var "))
        .unwrap_or(trimmed);
    let (lhs, rhs) = without_kw.split_once('=')?;
    if rhs.starts_with('=') {
        return None;
    }
    let lhs_ident = lhs.split(':').next()?.trim();
    let rhs_ident = rhs
        .trim()
        .strip_prefix("&mut ")
        .or_else(|| rhs.trim().strip_prefix('&'))
        .unwrap_or(rhs.trim())
        .trim();
    (is_simple_ident(lhs_ident) && is_simple_ident(rhs_ident)).then_some((lhs_ident, rhs_ident))
}

fn is_simple_ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || matches!(ch, '_' | '$'))
        && s.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$'))
}

/// Extract fields read via JS/TS object destructuring (`const { a, b: alias, c = 1 } = payload;`,
/// including multiline destructuring) and report whether rest destructuring (`...rest`) captures
/// all remaining fields.
fn collect_destructured_fields(aliases: &[String], body: &str) -> (BTreeSet<String>, bool) {
    let code = body
        .lines()
        .map(strip_code_line_literals_and_comments)
        .collect::<Vec<_>>()
        .join(" ");
    let mut fields = BTreeSet::new();
    let mut has_rest = false;
    let bytes = code.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'{' {
            i += 1;
            continue;
        }
        let Some(close) = find_matching_brace(&code, i) else {
            break;
        };
        let after_brace = code[close + 1..].trim_start();
        if let Some(after_eq) = after_brace.strip_prefix('=')
            && !after_eq.starts_with('=')
        {
            let rhs_raw = after_eq.trim_start();
            let rhs_ident = rhs_raw
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$')))
                .next()
                .unwrap_or("");
            let rhs_after = rhs_raw[rhs_ident.len()..].trim_start();
            let is_direct_alias = !rhs_ident.is_empty()
                && !rhs_after.starts_with('.')
                && !rhs_after.starts_with('[')
                && aliases.iter().any(|alias| alias == rhs_ident);
            if is_direct_alias {
                parse_destructure_pattern(&code[i + 1..close], &mut fields, &mut has_rest);
                i = close + 1;
                continue;
            }
        }
        i += 1;
    }
    (fields, has_rest)
}

fn find_matching_brace(code: &str, open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, ch) in code[open_idx..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open_idx + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_destructure_pattern(inside: &str, fields: &mut BTreeSet<String>, has_rest: &mut bool) {
    for part in split_top_level_commas(inside) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("...") {
            *has_rest = true;
            continue;
        }
        let key = trimmed.split([':', '=']).next().unwrap_or("").trim();
        if is_simple_ident(key) {
            fields.insert(key.to_string());
        }
    }
}

fn handler_reads_field(body: &str, param_name: &str, field: &str) -> bool {
    let dot_needle = format!("{param_name}.{field}");
    let opt_chain_needle = format!("{param_name}?.{field}");
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        if contains_bounded_token(trimmed, &dot_needle, true)
            || contains_bounded_token(trimmed, &opt_chain_needle, true)
        {
            return true;
        }
        if trimmed.contains(&format!("{param_name}[\"{field}\"]"))
            || trimmed.contains(&format!("{param_name}['{field}']"))
            || trimmed.contains(&format!("getattr({param_name}, \"{field}\""))
            || trimmed.contains(&format!("getattr({param_name}, '{field}'"))
        {
            return true;
        }
    }
    false
}

fn binding_is_forwarded_whole(param_name: &str, body: &str) -> bool {
    let dump_markers = [
        format!("{param_name}.model_dump("),
        format!("{param_name}.dict("),
        format!("asdict({param_name})"),
        format!("vars({param_name})"),
        format!("json.dumps({param_name}"),
        format!("JSON.stringify({param_name}"),
    ];
    if dump_markers
        .iter()
        .any(|marker| contains_bounded_token(body, marker, true))
    {
        return true;
    }
    let unpack_needle = format!("**{param_name}");
    let js_spread_needle = format!("...{param_name}");
    for (idx, line) in body.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        let code = strip_code_line_literals_and_comments(trimmed);
        if has_prefix_unpack(&code, &unpack_needle) || has_prefix_unpack(&code, &js_spread_needle) {
            return true;
        }
        if idx > 0
            && !trimmed.starts_with("def ")
            && !trimmed.starts_with("async def ")
            && is_passed_as_call_arg(&code, param_name)
        {
            return true;
        }
    }
    false
}

fn has_prefix_unpack(code: &str, needle: &str) -> bool {
    let bytes = code.as_bytes();
    code.match_indices(needle).any(|(idx, _)| {
        let before_ok = code[..idx]
            .trim_end()
            .chars()
            .next_back()
            .is_none_or(|ch| matches!(ch, '(' | ',' | '{' | '[' | ':' | '=' | ';'));
        let after_ok = bytes
            .get(idx + needle.len())
            .is_none_or(|&b| !(b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'['));
        before_ok && after_ok
    })
}

const CONTROL_FLOW_KEYWORDS: &[&str] = &[
    "if", "elif", "while", "for", "switch", "catch", "return", "yield", "await", "assert", "and",
    "or", "not", "in", "is", "typeof", "delete", "match", "else", "case", "with", "throw",
];

fn is_passed_as_call_arg(code: &str, param_name: &str) -> bool {
    let bytes = code.as_bytes();
    for (open_idx, ch) in code.char_indices() {
        if ch != '(' {
            continue;
        }
        if !is_call_open_paren(code, bytes, open_idx) {
            continue;
        }
        let Some(close_idx) = find_matching_paren(code, open_idx) else {
            continue;
        };
        let args_str = &code[open_idx + 1..close_idx];
        for arg in split_top_level_commas(args_str) {
            let trimmed = arg.trim();
            // Handle Python keyword arguments like `fn(data=payload)` while rejecting `fn(param == None)`.
            let value = if let Some((lhs, rhs)) = trimmed.split_once('=')
                && !rhs.starts_with('=')
                && is_simple_ident(lhs.trim())
            {
                rhs.trim()
            } else {
                trimmed
            };
            let stripped = value
                .strip_prefix("&mut ")
                .or_else(|| value.strip_prefix('&'))
                .or_else(|| value.strip_prefix("..."))
                .or_else(|| value.strip_prefix("**"))
                .unwrap_or(value)
                .trim();
            if stripped == param_name {
                return true;
            }
        }
    }
    false
}

fn is_call_open_paren(code: &str, bytes: &[u8], open_idx: usize) -> bool {
    let before = code[..open_idx].trim_end();
    if before.is_empty() {
        return false;
    }
    let last_byte = bytes[before.len() - 1];
    if !(last_byte.is_ascii_alphanumeric() || matches!(last_byte, b'_' | b'$' | b'>')) {
        return false;
    }
    let ident = before
        .rsplit(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$')))
        .next()
        .unwrap_or("");
    !ident.is_empty() && !CONTROL_FLOW_KEYWORDS.contains(&ident)
}

fn find_matching_paren(code: &str, open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, ch) in code[open_idx..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open_idx + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn split_top_level_commas(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        match ch {
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            '{' => brace += 1,
            '}' => brace = brace.saturating_sub(1),
            ',' if paren == 0 && bracket == 0 && brace == 0 => {
                parts.push(&text[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start <= text.len() {
        parts.push(&text[start..]);
    }
    parts
}
