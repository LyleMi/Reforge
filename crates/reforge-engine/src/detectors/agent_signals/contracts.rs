use std::collections::BTreeMap;

use globset::{Glob, GlobSet, GlobSetBuilder};

use crate::config::{ArchitectureConfig, LayerRuleConfig};
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::facts::{FileLayerFacts, WorkspaceFacts};
use crate::model::{DetectedEvidence, RelatedLocation, Rule};

mod capabilities;
mod imports;
use imports::{call_matches, import_matches};

pub(super) fn detect(facts: &WorkspaceFacts, config: &ArchitectureConfig) -> Vec<DetectedEvidence> {
    let mut detections = Vec::new();
    for layer in &config.layers {
        evaluate_layer_rule(&facts.layer_facts, layer, &mut detections);
    }
    for capability in &config.capabilities {
        capabilities::evaluate_capability_rule(&facts.capability_ast, capability, &mut detections);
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

    for (path, file_facts) in layer_facts {
        if !from_set.is_match(path) || exempt_set.as_ref().is_some_and(|set| set.is_match(path)) {
            continue;
        }
        check_file_layer_violations(path, &file_facts.imports, rule, MatchTarget::Import, out);
        if !rule.forbid_call.is_empty() {
            check_file_layer_violations(path, &file_facts.calls, rule, MatchTarget::Call, out);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum MatchTarget {
    Import,
    Call,
}

impl MatchTarget {
    pub(super) fn matches(self, observed: &str, forbidden: &str) -> bool {
        match self {
            Self::Import => import_matches(observed, forbidden),
            Self::Call => call_matches(observed, forbidden),
        }
    }

    pub(super) fn key_segment(self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::Call => "call",
        }
    }

    pub(super) fn verb(self) -> &'static str {
        match self {
            Self::Import => "importing",
            Self::Call => "calling",
        }
    }
}

fn check_file_layer_violations(
    rel_path: &str,
    items: &[(usize, String)],
    rule: &LayerRuleConfig,
    target: MatchTarget,
    out: &mut Vec<DetectedEvidence>,
) {
    let forbidden_list = match target {
        MatchTarget::Import => &rule.forbid_import,
        MatchTarget::Call => &rule.forbid_call,
    };
    let mut ordinals = BTreeMap::<&str, usize>::new();
    for (line_no, observed) in items {
        for forbidden in forbidden_list {
            if !target.matches(observed, forbidden) {
                continue;
            }
            let ord = next_ordinal(&mut ordinals, forbidden.as_str());
            out.push(contract_detection(
                rel_path,
                *line_no,
                &rule.name,
                format_ordinal_key(target.key_segment(), forbidden, ord),
                format!(
                    "architecture layer `{}` forbids {} `{forbidden}` in {rel_path}",
                    rule.name,
                    target.verb()
                ),
                Vec::new(),
            ));
        }
    }
}

pub(super) fn next_ordinal<K: Ord>(ordinals: &mut BTreeMap<K, usize>, key: K) -> usize {
    let ord = ordinals.entry(key).or_insert(0);
    *ord += 1;
    *ord
}

pub(super) fn format_ordinal_key(prefix: &str, item: &str, ordinal: usize) -> String {
    if ordinal == 1 {
        format!("{prefix}:{item}")
    } else {
        format!("{prefix}:{item}#{ordinal}")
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
        related.push(RelatedLocation {
            path: path.to_string(),
            line,
            name: Some(rule_name.to_string()),
            entity_key: Some(format!("contract:{rule_name}:{path}:{discriminator}")),
        });
    }
    DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::ArchitectureContract,
            path,
            Some(line),
            message,
            Vec::new(),
        )
        .with_related_locations(related)
        .with_symbol_subject("contract", rule_name, Some(discriminator)),
    )
}

pub(super) fn compile_globs(patterns: &[String]) -> Option<GlobSet> {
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
