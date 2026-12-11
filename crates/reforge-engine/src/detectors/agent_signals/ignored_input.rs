use std::collections::BTreeMap;
use std::path::Path;

use crate::detectors::facts::{
    BoundaryEntry, BoundarySchema, WorkspaceFacts, contains_bounded_token, is_cli_flag_unused,
    strip_code_line_literals_and_comments,
};
use crate::detectors::similarity::SourceFile;
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, RelatedLocation, Rule};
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
    for flag in &facts.cli_flags {
        if is_cli_flag_unused(flag, &facts.identifier_counts) {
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
                    entity_key: Some(format!(
                        "cli_flag:{}:{}:{}",
                        flag.path, flag.line, flag.raw_flag
                    )),
                }])
                .with_symbol_subject(
                    "cli_flag",
                    &flag.raw_flag,
                    Some(format!("L{}", flag.line)),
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
            check_handler_schema_usage(entry, param_name, schema, &body, out);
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

fn check_handler_schema_usage(
    entry: &BoundaryEntry,
    param_name: &str,
    schema: &BoundarySchema,
    body: &str,
    out: &mut Vec<DetectedEvidence>,
) {
    if binding_is_forwarded_whole(param_name, body) {
        return;
    }
    let mut used = Vec::new();
    let mut ignored = Vec::new();
    for (field, field_line) in &schema.fields {
        if handler_reads_field(body, param_name, field) {
            used.push(field.as_str());
        } else {
            ignored.push((field.as_str(), *field_line));
        }
    }
    if used.is_empty() || ignored.is_empty() {
        return;
    }
    let ignored_names = ignored
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join(", ");
    let mut related = vec![
        RelatedLocation {
            path: entry.path.clone(),
            line: entry.line,
            name: Some(entry.handler_name.clone()),
            entity_key: Some(format!(
                "route:{}:{}:{}",
                entry.path, entry.line, entry.handler_name
            )),
        },
        RelatedLocation {
            path: schema.path.clone(),
            line: schema.line,
            name: Some(schema.name.clone()),
            entity_key: Some(format!("schema:{}:{}", schema.path, schema.name)),
        },
    ];
    for (field_name, field_line) in &ignored {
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

    out.push(DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::IgnoredBoundaryInput,
            entry.path.clone(),
            Some(entry.line),
            format!(
                "handler `{}` reads `{}` fields directly but ignores `{}` from `{}`",
                entry.handler_name, param_name, ignored_names, schema.name
            ),
            vec![DetectedMeasurement::measurement(
                MetricId::FunctionLoc,
                entry.span_lines(),
                "lines",
            )],
        )
        .with_related_locations(related)
        .with_symbol_subject(
            "handler",
            &entry.handler_name,
            Some(format!("{}:L{}", schema.name, entry.line)),
        ),
    ));
}

fn handler_reads_field(body: &str, param_name: &str, field: &str) -> bool {
    let dot_needle = format!("{param_name}.{field}");
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        if contains_bounded_token(trimmed, &dot_needle, true) {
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
    ];
    if dump_markers
        .iter()
        .any(|marker| contains_bounded_token(body, marker, true))
    {
        return true;
    }
    if contains_double_star_unpack(body, param_name) {
        return true;
    }
    for line in body.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.starts_with('#')
            || trimmed.starts_with("def ")
            || trimmed.starts_with("async def ")
        {
            continue;
        }
        if is_passed_as_call_arg(trimmed, param_name) {
            return true;
        }
    }
    false
}

fn contains_double_star_unpack(body: &str, param_name: &str) -> bool {
    let needle = format!("**{param_name}");
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        let code = strip_code_line_literals_and_comments(trimmed);
        let bytes = code.as_bytes();
        for (idx, _) in code.match_indices(&needle) {
            let previous = code[..idx].trim_end().chars().next_back();
            let before_ok =
                previous.is_none_or(|ch| matches!(ch, '(' | ',' | '{' | '[' | ':' | '=' | ';'));
            let after_idx = idx + needle.len();
            let after_ok = after_idx >= bytes.len() || {
                let b = bytes[after_idx];
                !(b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'[')
            };
            if before_ok && after_ok {
                return true;
            }
        }
    }
    false
}

fn is_passed_as_call_arg(line: &str, param_name: &str) -> bool {
    let code = strip_code_line_literals_and_comments(line);
    if !code.contains('(') {
        return false;
    }
    let bytes = code.as_bytes();
    for (idx, _) in code.match_indices(param_name) {
        let after_idx = idx + param_name.len();
        let before_byte = idx.checked_sub(1).and_then(|i| bytes.get(i)).copied();
        let after_byte = bytes.get(after_idx).copied();
        let before_delim = matches!(before_byte, Some(b'(' | b',' | b' ' | b'='));
        let after_delim = matches!(after_byte, Some(b')' | b',' | b' '));
        let not_attr = after_byte != Some(b'.') && after_byte != Some(b'[');
        let not_ident_char = before_byte.is_none_or(|b| !(b.is_ascii_alphanumeric() || b == b'_'));
        if before_delim && after_delim && not_attr && not_ident_char {
            return true;
        }
    }
    false
}
