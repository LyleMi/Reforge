use std::collections::BTreeMap;

use globset::{GlobSet, GlobSetBuilder};

use crate::config::{ArchitectureConfig, LayerRuleConfig};
use crate::evidence_analysis::{
    DetectedEvidenceInput, format_ordinal_key, next_ordinal, related_location,
};
use crate::facts::{FileLayerFacts, WorkspaceFacts};
use crate::model::{DetectedEvidence, DetectedSubject, RelatedLocation, Rule};
use crate::pathing::compile_architecture_glob;

mod capabilities;
mod imports;
use imports::{CompiledCallPattern, CompiledImportPattern, normalize_observed_call};

pub(super) fn detect(facts: &WorkspaceFacts, config: &ArchitectureConfig) -> Vec<DetectedEvidence> {
    let mut detections = Vec::new();
    for layer in &config.layers {
        evaluate_layer_rule(&facts.layer_facts, layer, &mut detections);
    }
    for capability in &config.capabilities {
        capabilities::evaluate_capability_rule(
            &facts.capability_ast,
            &facts.layer_facts,
            capability,
            &mut detections,
        );
    }
    detections
}

fn evaluate_layer_rule(
    layer_facts: &BTreeMap<String, FileLayerFacts>,
    rule: &LayerRuleConfig,
    out: &mut Vec<DetectedEvidence>,
) {
    let Some(from_set) = compile_globs(&rule.from) else {
        return;
    };
    let exempt_set = compile_globs(&rule.exempt);
    let matchers =
        CompiledRuleMatchers::new(&rule.name, &rule.forbid_import, &rule.forbid_call, None);

    for (path, file_facts) in layer_facts {
        if !from_set.is_match(path) || exempt_set.as_ref().is_some_and(|set| set.is_match(path)) {
            continue;
        }
        matchers.emit_file_violations(path, file_facts, false, out);
    }
}

pub(super) struct CompiledRuleMatchers<'a> {
    rule_name: &'a str,
    owners_joined: Option<String>,
    imports: Vec<CompiledImportPattern<'a>>,
    calls: Vec<CompiledCallPattern<'a>>,
}

impl<'a> CompiledRuleMatchers<'a> {
    pub(super) fn new(
        rule_name: &'a str,
        forbid_imports: &'a [String],
        forbid_calls: &'a [String],
        capability_owners: Option<&[String]>,
    ) -> Self {
        Self {
            rule_name,
            owners_joined: capability_owners.map(|owners| owners.join(", ")),
            imports: forbid_imports
                .iter()
                .filter_map(|item| CompiledImportPattern::compile(item))
                .collect(),
            calls: forbid_calls
                .iter()
                .filter_map(|item| CompiledCallPattern::compile(item))
                .collect(),
        }
    }

    pub(super) fn emit_file_violations(
        &self,
        rel_path: &str,
        facts: &FileLayerFacts,
        skip_inline_tests: bool,
        out: &mut Vec<DetectedEvidence>,
    ) {
        let is_cap = self.owners_joined.is_some();
        if !self.imports.is_empty() {
            let key_prefix = if is_cap {
                "capability:import"
            } else {
                "import"
            };
            self.emit_items(
                rel_path,
                key_prefix,
                "importing",
                facts
                    .imports
                    .iter()
                    .filter(|item| !skip_inline_tests || !item.in_inline_test),
                |observed, emit| {
                    let lower = observed.to_ascii_lowercase();
                    for pattern in &self.imports {
                        if pattern.matches_lower(&lower) {
                            emit(pattern.raw);
                        }
                    }
                },
                out,
            );
        }
        if !self.calls.is_empty() {
            let key_prefix = if is_cap { "capability:call" } else { "call" };
            self.emit_items(
                rel_path,
                key_prefix,
                "calling",
                facts
                    .calls
                    .iter()
                    .filter(|item| !skip_inline_tests || !item.in_inline_test),
                |observed, emit| {
                    let normalized = normalize_observed_call(observed);
                    for pattern in &self.calls {
                        if pattern.matches_normalized(&normalized) {
                            emit(pattern.raw);
                        }
                    }
                },
                out,
            );
        }
    }

    fn emit_items<'b>(
        &self,
        rel_path: &str,
        key_prefix: &str,
        verb: &str,
        items: impl Iterator<Item = &'b crate::facts::AstSymbolOccurrence>,
        mut for_each_match: impl FnMut(&str, &mut dyn FnMut(&'a str)),
        out: &mut Vec<DetectedEvidence>,
    ) {
        let mut ordinals = BTreeMap::<&str, usize>::new();
        for item in items {
            for_each_match(item.text.as_str(), &mut |forbidden: &'a str| {
                let ord = next_ordinal(&mut ordinals, forbidden);
                let message = match &self.owners_joined {
                    Some(owners) => format!(
                        "architecture capability `{}` forbids {verb} `{forbidden}` in {rel_path} outside [{owners}]",
                        self.rule_name
                    ),
                    None => format!(
                        "architecture layer `{}` forbids {verb} `{forbidden}` in {rel_path}",
                        self.rule_name
                    ),
                };
                out.push(contract_detection(
                    rel_path,
                    item.line,
                    self.rule_name,
                    format_ordinal_key(key_prefix, forbidden, ord),
                    message,
                    Vec::new(),
                ));
            });
        }
    }
}

pub(super) fn contract_detection(
    path: &str,
    line: usize,
    rule_name: &str,
    discriminator: String,
    message: String,
    mut related: Vec<RelatedLocation>,
) -> DetectedEvidence {
    if related.is_empty() {
        related.push(related_location(
            path,
            line,
            Some(rule_name.to_string()),
            Some(format!("contract:{rule_name}:{path}:{discriminator}")),
        ));
    }
    DetectedEvidence::from(
        DetectedEvidenceInput::with_subject(
            Rule::ArchitectureContract,
            DetectedSubject::symbol("contract", rule_name, Some(discriminator)),
            path,
            Some(line),
            message,
            Vec::new(),
        )
        .with_related_locations(related),
    )
}

pub(super) enum CompiledScopeGlobs {
    Unscoped,
    Matched(GlobSet),
    Invalid,
}

pub(super) fn compile_scope_globs(patterns: &[String]) -> CompiledScopeGlobs {
    let mut builder = GlobSetBuilder::new();
    let mut non_empty = 0usize;
    let mut added = 0usize;
    for pattern in patterns {
        if crate::pathing::normalize_glob_pattern(pattern).is_empty() {
            continue;
        }
        non_empty += 1;
        if let Ok(glob) = compile_architecture_glob(pattern) {
            builder.add(glob);
            added += 1;
        }
    }
    if non_empty == 0 {
        return CompiledScopeGlobs::Unscoped;
    }
    if added == 0 {
        return CompiledScopeGlobs::Invalid;
    }
    match builder.build() {
        Ok(set) => CompiledScopeGlobs::Matched(set),
        Err(_) => CompiledScopeGlobs::Invalid,
    }
}

pub(super) fn compile_globs(patterns: &[String]) -> Option<GlobSet> {
    match compile_scope_globs(patterns) {
        CompiledScopeGlobs::Matched(set) => Some(set),
        CompiledScopeGlobs::Unscoped | CompiledScopeGlobs::Invalid => None,
    }
}
