use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use globset::{Glob, GlobSet, GlobSetBuilder};

use crate::detectors::facts::{
    AccessMode, BoundaryEntry, ResourceAccess, WorkspaceFacts, contains_bounded_token,
    strip_code_line_literals_and_comments_for_family,
};
use crate::detectors::similarity::SourceFile;
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::lang::{LanguageFamily, adapter_for_path};
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, RelatedLocation, Rule};
use crate::scan::config::{ArchitectureConfig, EffectRuleConfig, LayerRuleConfig, OwnerRuleConfig};
use crate::scan::paths::relative_path;

use super::contracts_imports::{
    contains_call_expression, extract_file_import_statements, import_matches, is_c_like_path,
    is_comment_line, is_definition_line, single_line_definition_body,
};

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
    let family = adapter_for_path(&source.path).map(|adapter| adapter.family);
    let is_c_like = is_c_like_path(&source.path);
    let (import_stmts, import_line_numbers) =
        extract_file_import_statements(&source.source, family, is_c_like);

    check_file_import_violations(rel_path, &import_stmts, rule, out);
    if !rule.forbid_call.is_empty() {
        check_file_call_violations(
            &FileCallCheck {
                rel_path,
                source: &source.source,
                family,
                is_c_like,
                import_line_numbers: &import_line_numbers,
            },
            rule,
            out,
        );
    }
}

fn check_file_import_violations(
    rel_path: &str,
    import_stmts: &[(usize, String)],
    rule: &LayerRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    let mut import_ordinals = BTreeMap::<&str, usize>::new();
    for (line_no, stmt) in import_stmts {
        for forbidden in &rule.forbid_import {
            if !import_matches(stmt, forbidden) {
                continue;
            }
            let ord = next_ordinal(&mut import_ordinals, forbidden.as_str());
            out.push(contract_detection(ContractEmission {
                path: rel_path,
                line: *line_no,
                rule_name: &rule.name,
                discriminator: format_ordinal_key("import", forbidden, ord),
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

struct FileCallCheck<'a> {
    rel_path: &'a str,
    source: &'a str,
    family: Option<LanguageFamily>,
    is_c_like: bool,
    import_line_numbers: &'a BTreeSet<usize>,
}

fn check_file_call_violations(
    ctx: &FileCallCheck<'_>,
    rule: &LayerRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    let mut call_ordinals = BTreeMap::<&str, usize>::new();
    for (index, line) in ctx.source.lines().enumerate() {
        let line_no = index + 1;
        if ctx.import_line_numbers.contains(&line_no) {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || is_comment_line(trimmed, ctx.family, ctx.is_c_like) {
            continue;
        }
        let code_only = strip_code_line_literals_and_comments_for_family(trimmed, ctx.family);
        let Some(call_region) = callable_region_for_line(trimmed, &code_only) else {
            continue;
        };
        for forbidden_call in &rule.forbid_call {
            if !contains_call_expression(call_region, forbidden_call) {
                continue;
            }
            let ord = next_ordinal(&mut call_ordinals, forbidden_call.as_str());
            out.push(contract_detection(ContractEmission {
                path: ctx.rel_path,
                line: line_no,
                rule_name: &rule.name,
                discriminator: format_ordinal_key("call", forbidden_call, ord),
                message: format!(
                    "architecture layer `{}` forbids calling `{forbidden_call}` in {}",
                    rule.name, ctx.rel_path
                ),
                span_lines: None,
                related: Vec::new(),
            }));
        }
    }
}

fn callable_region_for_line<'a>(trimmed: &str, code_only: &'a str) -> Option<&'a str> {
    if is_definition_line(trimmed) {
        single_line_definition_body(code_only)
    } else {
        Some(code_only)
    }
}

fn next_ordinal<K: Ord>(ordinals: &mut BTreeMap<K, usize>, key: K) -> usize {
    let ord = ordinals.entry(key).or_insert(0);
    *ord += 1;
    *ord
}

fn format_ordinal_key(prefix: &str, item: &str, ordinal: usize) -> String {
    if ordinal == 1 {
        format!("{prefix}:{item}")
    } else {
        format!("{prefix}:{item}#{ordinal}")
    }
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

    let allowed_locs = collect_allowed_owner_locations(resources, rule, &resource_glob, &allowed_set);
    let mut ordinals = BTreeMap::<(&str, &str, String), usize>::new();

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
        let ordinal = next_ordinal(
            &mut ordinals,
            (access.path.as_str(), op_label, resource_id.clone()),
        );
        out.push(build_owner_violation(&OwnerViolationSpec {
            access,
            rule,
            op_label,
            resource_id: &resource_id,
            ordinal,
            allowed_locs: &allowed_locs,
        }));
    }
}

struct OwnerViolationSpec<'a> {
    access: &'a ResourceAccess,
    rule: &'a OwnerRuleConfig,
    op_label: &'a str,
    resource_id: &'a str,
    ordinal: usize,
    allowed_locs: &'a [RelatedLocation],
}

fn collect_allowed_owner_locations(
    resources: &[ResourceAccess],
    rule: &OwnerRuleConfig,
    resource_glob: &GlobSet,
    allowed_set: &GlobSet,
) -> Vec<RelatedLocation> {
    resources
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
        .collect()
}

fn build_owner_violation(spec: &OwnerViolationSpec<'_>) -> DetectedEvidence {
    let discriminator = format_ordinal_key(
        &format!("owner:{}", spec.op_label),
        spec.resource_id,
        spec.ordinal,
    );
    let mut related = vec![RelatedLocation {
        path: spec.access.path.clone(),
        line: spec.access.line,
        name: Some(spec.resource_id.to_string()),
        entity_key: Some(format!(
            "owner_violation:{}:{}:{}#{}",
            spec.rule.name, spec.access.path, spec.resource_id, spec.ordinal
        )),
    }];
    related.extend_from_slice(spec.allowed_locs);
    contract_detection(ContractEmission {
        path: &spec.access.path,
        line: spec.access.line,
        rule_name: &spec.rule.name,
        discriminator,
        message: format!(
            "architecture owner `{}` forbids {} of `{}` outside [{}]",
            spec.rule.name,
            spec.op_label,
            spec.resource_id,
            spec.rule.allowed.join(", ")
        ),
        span_lines: None,
        related,
    })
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
    let mut forbid_ordinals = BTreeMap::<(&str, &str, &str, &str), usize>::new();
    let mut guard_ordinals = BTreeMap::<(&str, &str, &str), usize>::new();

    for entry in boundaries {
        let exempted = exempt_set
            .as_ref()
            .is_some_and(|set| set.is_match(&entry.path) || set.is_match(&entry.route_path));
        if exempted || !entry_matches_selector(entry, &rule.entry, selector_glob.as_ref()) {
            continue;
        }
        check_forbidden_effects(entry, rule, &mut forbid_ordinals, out);
        check_required_guards(entry, rule, &mut guard_ordinals, out);
    }
}

fn check_forbidden_effects<'a>(
    entry: &'a BoundaryEntry,
    rule: &'a EffectRuleConfig,
    ordinals: &mut BTreeMap<(&'a str, &'a str, &'a str, &'a str), usize>,
    out: &mut Vec<DetectedEvidence>,
) {
    for forbidden in &rule.forbid {
        let violated = match forbidden.as_str() {
            "db_write" => entry.has_db_write,
            "file_write" => entry.has_file_write,
            "any_write" => entry.has_any_write() || entry.has_write_call,
            _ => false,
        };
        if !violated {
            continue;
        }
        let ordinal = next_ordinal(
            ordinals,
            (
                entry.path.as_str(),
                entry.route_path.as_str(),
                entry.handler_name.as_str(),
                forbidden.as_str(),
            ),
        );
        out.push(build_forbidden_effect_detection(
            entry, rule, forbidden, ordinal,
        ));
    }
}

fn build_forbidden_effect_detection(
    entry: &BoundaryEntry,
    rule: &EffectRuleConfig,
    forbidden: &str,
    ordinal: usize,
) -> DetectedEvidence {
    let base = format!(
        "{}:{}:{}",
        entry.method.as_str(),
        entry.route_path,
        entry.handler_name
    );
    let discriminator = format_ordinal_key(&format!("forbid:{forbidden}"), &base, ordinal);
    let mut related = vec![RelatedLocation {
        path: entry.path.clone(),
        line: entry.line,
        name: Some(entry.handler_name.clone()),
        entity_key: Some(format!(
            "effect_entry:{}:{}:{}:{}",
            rule.name, entry.path, entry.route_path, entry.handler_name
        )),
    }];
    for (write_idx, write_line) in entry.write_lines.iter().enumerate() {
        related.push(RelatedLocation {
            path: entry.path.clone(),
            line: *write_line,
            name: Some(forbidden.to_string()),
            entity_key: Some(format!(
                "effect_write:{}:{}:#{}",
                entry.path,
                entry.handler_name,
                write_idx + 1
            )),
        });
    }
    contract_detection(ContractEmission {
        path: &entry.path,
        line: entry.line,
        rule_name: &rule.name,
        discriminator,
        message: format!(
            "architecture effect `{}` forbids `{forbidden}` in {} `{}` (`{}`)",
            rule.name,
            entry.method.as_str(),
            entry.route_path,
            entry.handler_name
        ),
        span_lines: Some(entry.span_lines()),
        related,
    })
}

fn check_required_guards<'a>(
    entry: &'a BoundaryEntry,
    rule: &EffectRuleConfig,
    ordinals: &mut BTreeMap<(&'a str, &'a str, &'a str), usize>,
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
    if satisfied {
        return;
    }
    let ordinal = next_ordinal(
        ordinals,
        (
            entry.path.as_str(),
            entry.route_path.as_str(),
            entry.handler_name.as_str(),
        ),
    );
    let base = format!(
        "{}:{}:{}",
        entry.method.as_str(),
        entry.route_path,
        entry.handler_name
    );
    out.push(contract_detection(ContractEmission {
        path: &entry.path,
        line: entry.line,
        rule_name: &rule.name,
        discriminator: format_ordinal_key("require_guard", &base, ordinal),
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
