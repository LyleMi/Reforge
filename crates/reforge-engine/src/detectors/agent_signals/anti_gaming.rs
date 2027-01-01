use std::collections::BTreeMap;

use crate::evidence_analysis::DetectedEvidenceInput;
use crate::facts::WorkspaceFacts;
use crate::model::{DetectedEvidence, DetectedSubject, RelatedLocation, Rule};

pub(super) fn detect(facts: &WorkspaceFacts) -> Vec<DetectedEvidence> {
    let mut ordinals = BTreeMap::<(&str, &str, Option<&str>), usize>::new();

    facts
        .gaming
        .iter()
        .map(|item| {
            let kind_label = item.kind.label();
            let count = ordinals
                .entry((item.path.as_str(), kind_label, item.symbol.as_deref()))
                .or_insert(0);
            *count += 1;
            let ordinal = *count;

            let anchor_name = item
                .symbol
                .clone()
                .unwrap_or_else(|| format!("{kind_label}#{ordinal}"));
            let entity_key = match &item.symbol {
                Some(symbol) if ordinal == 1 => {
                    format!("anti_gaming:{kind_label}:{}:{symbol}", item.path)
                }
                Some(symbol) => {
                    format!("anti_gaming:{kind_label}:{}:{symbol}#{ordinal}", item.path)
                }
                None => format!("anti_gaming:{kind_label}:{}:#{ordinal}", item.path),
            };
            let subject = if let Some(symbol) = &item.symbol {
                let signature = if ordinal == 1 {
                    kind_label.to_string()
                } else {
                    format!("{kind_label}#{ordinal}")
                };
                DetectedSubject::symbol("function", symbol, Some(signature))
            } else {
                DetectedSubject::symbol(kind_label, &anchor_name, None)
            };
            DetectedEvidence::from(
                DetectedEvidenceInput::with_subject(
                    Rule::AntiGaming,
                    subject,
                    item.path.clone(),
                    Some(item.line),
                    format!("[{kind_label}] {}", item.message),
                    Vec::new(),
                )
                .with_related_locations(vec![RelatedLocation {
                    path: item.path.clone(),
                    line: item.line,
                    name: Some(anchor_name),
                    entity_key: Some(entity_key),
                }]),
            )
        })
        .collect()
}
