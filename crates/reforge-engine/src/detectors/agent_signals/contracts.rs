use std::path::Path;

use globset::{Glob, GlobSet, GlobSetBuilder};

use crate::detectors::facts::{
    AccessMode, BoundaryEntry, ResourceAccess, WorkspaceFacts, contains_bounded_token,
    strip_code_line_literals_and_comments_for_family,
};
use crate::detectors::similarity::SourceFile;
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, RelatedLocation, Rule};
use crate::scan::config::{ArchitectureConfig, EffectRuleConfig, LayerRuleConfig, OwnerRuleConfig};
use crate::scan::paths::relative_path;

struct ContractEmission<'a> {
    path: &'a str,
    line: usize,
    rule_name: &'a str,
    discriminator: String,
    message: String,
    span_lines: Option<usize>,
    related: Vec<RelatedLocation>,
}

pub(super) fn detect(
    root: &Path,
    sources: &[SourceFile],
    facts: &WorkspaceFacts,
    config: &ArchitectureConfig,
) -> Vec<DetectedEvidence> {
    let mut detections = Vec::new();
    for layer in &config.layers {
        evaluate_layer_rule(root, sources, layer, &mut detections);
    }
    for owner in &config.owners {
        evaluate_owner_rule(&facts.resources, owner, &mut detections);
    }
    for effect in &config.effects {
        evaluate_effect_rule(&facts.boundaries, effect, &mut detections);
    }
    detections
}

fn evaluate_layer_rule(
    root: &Path,
    sources: &[SourceFile],
    rule: &LayerRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    let Some(from_set) = compile_globs(&rule.from) else {
        return;
    };
    let exempt_set = compile_globs(&rule.exempt);

    for source in sources {
        let path = relative_path(root, &source.display_path);
        if !from_set.is_match(&path) || exempt_set.as_ref().is_some_and(|set| set.is_match(&path)) {
            continue;
        }
        check_file_layer_violations(&path, source, rule, out);
    }
}

fn check_file_layer_violations(
    rel_path: &str,
    source: &SourceFile,
    rule: &LayerRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    for (index, line) in source.source.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', '/', '*']) {
            continue;
        }
        check_line_import_violation(rel_path, index + 1, trimmed, rule, out);
        check_line_call_violation(rel_path, index + 1, trimmed, rule, out);
    }
}

fn check_line_import_violation(
    rel_path: &str,
    line_no: usize,
    trimmed: &str,
    rule: &LayerRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    if !is_import_line(trimmed) {
        return;
    }
    let no_comment = trimmed
        .split("//")
        .next()
        .unwrap_or(trimmed)
        .split('#')
        .next()
        .unwrap_or(trimmed);
    for forbidden in &rule.forbid_import {
        if import_matches(no_comment, forbidden) {
            out.push(contract_detection(ContractEmission {
                path: rel_path,
                line: line_no,
                rule_name: &rule.name,
                discriminator: format!("import:{forbidden}:L{line_no}"),
                message: format!(
                    "architecture layer `{}` forbids importing `{forbidden}` in {rel_path}",
                    rule.name
                ),
                span_lines: None,
                related: Vec::new(),
            }));
        }
    }
}

fn check_line_call_violation(
    rel_path: &str,
    line_no: usize,
    trimmed: &str,
    rule: &LayerRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    if is_definition_line(trimmed) {
        return;
    }
    let family = crate::lang::adapter_for_path(Path::new(rel_path)).map(|adapter| adapter.family);
    let code_only = strip_code_line_literals_and_comments_for_family(trimmed, family);
    for forbidden_call in &rule.forbid_call {
        if contains_bounded_token(&code_only, forbidden_call, false) {
            out.push(contract_detection(ContractEmission {
                path: rel_path,
                line: line_no,
                rule_name: &rule.name,
                discriminator: format!("call:{forbidden_call}:L{line_no}"),
                message: format!(
                    "architecture layer `{}` forbids calling `{forbidden_call}` in {rel_path}",
                    rule.name
                ),
                span_lines: None,
                related: Vec::new(),
            }));
        }
    }
}

fn is_definition_line(trimmed: &str) -> bool {
    [
        "fn ",
        "pub fn ",
        "pub(crate) fn ",
        "pub(super) fn ",
        "def ",
        "async def ",
        "function ",
        "export function ",
        "async function ",
    ]
    .iter()
    .any(|prefix| trimmed.starts_with(prefix))
}

fn is_import_line(trimmed: &str) -> bool {
    trimmed.starts_with("import ")
        || trimmed.starts_with("from ")
        || trimmed.starts_with("use ")
        || trimmed.starts_with("const ") && trimmed.contains("require(")
        || trimmed.starts_with("export ") && trimmed.contains(" from ")
}

fn import_matches(line: &str, forbidden: &str) -> bool {
    let normalized = forbidden.trim_matches('*').trim_matches('/');
    if normalized.is_empty() {
        return false;
    }
    let dotted = normalized.replace('/', ".");
    contains_bounded_token(line, normalized, false) || contains_bounded_token(line, &dotted, false)
}

fn evaluate_owner_rule(
    resources: &[ResourceAccess],
    rule: &OwnerRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    let Some(resource_glob) = compile_globs(std::slice::from_ref(&rule.resource)) else {
        return;
    };
    let Some(allowed_set) = compile_globs(&rule.allowed) else {
        return;
    };
    let check_read =
        rule.ops.is_empty() || rule.ops.iter().any(|op| op.eq_ignore_ascii_case("read"));
    let check_write =
        rule.ops.is_empty() || rule.ops.iter().any(|op| op.eq_ignore_ascii_case("write"));

    let allowed_locs = resources
        .iter()
        .filter(|access| {
            resource_glob.is_match(access.canonical_id()) && allowed_set.is_match(&access.path)
        })
        .take(3)
        .map(|access| RelatedLocation {
            path: access.path.clone(),
            line: access.line,
            name: Some(access.canonical_id()),
            entity_key: Some(format!("owner_allowed:{}:{}", rule.name, access.path)),
        })
        .collect::<Vec<_>>();

    for access in resources {
        let mode_matches = match access.access {
            AccessMode::Read => check_read,
            AccessMode::Write => check_write,
        };
        let resource_id = access.canonical_id();
        if !mode_matches
            || !resource_glob.is_match(&resource_id)
            || allowed_set.is_match(&access.path)
        {
            continue;
        }
        let op_label = match access.access {
            AccessMode::Read => "read",
            AccessMode::Write => "write",
        };
        let mut related = vec![RelatedLocation {
            path: access.path.clone(),
            line: access.line,
            name: Some(resource_id.clone()),
            entity_key: Some(format!(
                "owner_violation:{}:{}:{}:{}",
                rule.name, access.path, access.line, resource_id
            )),
        }];
        related.extend(allowed_locs.clone());
        out.push(contract_detection(ContractEmission {
            path: &access.path,
            line: access.line,
            rule_name: &rule.name,
            discriminator: format!("owner:{op_label}:{resource_id}:L{}", access.line),
            message: format!(
                "architecture owner `{}` forbids {op_label} of `{resource_id}` outside [{}]",
                rule.name,
                rule.allowed.join(", ")
            ),
            span_lines: None,
            related,
        }));
    }
}

fn evaluate_effect_rule(
    boundaries: &[BoundaryEntry],
    rule: &EffectRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    let exempt_set = compile_globs(&rule.exempt);
    let selector_glob = (!rule.entry.starts_with("http:"))
        .then(|| compile_globs(std::slice::from_ref(&rule.entry)))
        .flatten();
    for entry in boundaries {
        let exempted = exempt_set
            .as_ref()
            .is_some_and(|set| set.is_match(&entry.path) || set.is_match(&entry.route_path));
        if exempted || !entry_matches_selector(entry, &rule.entry, selector_glob.as_ref()) {
            continue;
        }
        check_forbidden_effects(entry, rule, out);
        check_required_guards(entry, rule, out);
    }
}

fn check_forbidden_effects(
    entry: &BoundaryEntry,
    rule: &EffectRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    for forbidden in &rule.forbid {
        let violated = match forbidden.as_str() {
            "db_write" => entry.has_db_write,
            "file_write" => entry.has_file_write,
            "any_write" => entry.has_any_write() || entry.has_write_call,
            _ => false,
        };
        if violated {
            let mut related = vec![RelatedLocation {
                path: entry.path.clone(),
                line: entry.line,
                name: Some(entry.handler_name.clone()),
                entity_key: Some(format!(
                    "effect_entry:{}:{}:{}",
                    rule.name, entry.path, entry.line
                )),
            }];
            for write_line in &entry.write_lines {
                related.push(RelatedLocation {
                    path: entry.path.clone(),
                    line: *write_line,
                    name: Some(forbidden.clone()),
                    entity_key: Some(format!("effect_write:{}:{write_line}", entry.path)),
                });
            }
            out.push(contract_detection(ContractEmission {
                path: &entry.path,
                line: entry.line,
                rule_name: &rule.name,
                discriminator: format!("forbid:{forbidden}:L{}", entry.line),
                message: format!(
                    "architecture effect `{}` forbids `{forbidden}` in {} `{}` (`{}`)",
                    rule.name,
                    entry.method.as_str(),
                    entry.route_path,
                    entry.handler_name
                ),
                span_lines: Some(entry.span_lines()),
                related,
            }));
        }
    }
}

fn check_required_guards(
    entry: &BoundaryEntry,
    rule: &EffectRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    if rule.require_guard.is_empty() {
        return;
    }
    let satisfied = rule.require_guard.iter().any(|required| {
        entry
            .guards
            .iter()
            .any(|guard| contains_bounded_token(guard, required, false))
    });
    if !satisfied {
        out.push(contract_detection(ContractEmission {
            path: &entry.path,
            line: entry.line,
            rule_name: &rule.name,
            discriminator: format!("require_guard:L{}", entry.line),
            message: format!(
                "architecture effect `{}` requires one of [{}] on {} `{}` (`{}`)",
                rule.name,
                rule.require_guard.join(", "),
                entry.method.as_str(),
                entry.route_path,
                entry.handler_name
            ),
            span_lines: Some(entry.span_lines()),
            related: Vec::new(),
        }));
    }
}

fn entry_matches_selector(
    entry: &BoundaryEntry,
    selector: &str,
    selector_glob: Option<&GlobSet>,
) -> bool {
    if let Some(method_spec) = selector.strip_prefix("http:") {
        if method_spec.eq_ignore_ascii_case("WRITE") {
            return entry.method.is_write();
        }
        if method_spec.eq_ignore_ascii_case("ANY") || method_spec == "*" {
            return true;
        }
        return entry.method.as_str().eq_ignore_ascii_case(method_spec);
    }
    selector_glob.is_some_and(|set| set.is_match(&entry.path) || set.is_match(&entry.route_path))
}

fn contract_detection(mut item: ContractEmission<'_>) -> DetectedEvidence {
    if item.related.is_empty() {
        item.related.push(RelatedLocation {
            path: item.path.to_string(),
            line: item.line,
            name: Some(item.rule_name.to_string()),
            entity_key: Some(format!(
                "contract:{}:{}:{}",
                item.rule_name, item.path, item.discriminator
            )),
        });
    }
    let metrics = item
        .span_lines
        .map(|span| {
            vec![DetectedMeasurement::measurement(
                MetricId::FunctionLoc,
                span,
                "lines",
            )]
        })
        .unwrap_or_default();
    DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::ArchitectureContract,
            item.path,
            Some(item.line),
            item.message,
            metrics,
        )
        .with_related_locations(item.related)
        .with_symbol_subject("contract", item.rule_name, Some(item.discriminator)),
    )
}

fn compile_globs(patterns: &[String]) -> Option<GlobSet> {
    if patterns.is_empty() {
        return None;
    }
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let glob = Glob::new(pattern).ok()?;
        builder.add(glob);
    }
    builder.build().ok()
}
