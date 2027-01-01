use std::collections::BTreeMap;

use crate::evidence_analysis::{
    DetectedEvidenceInput, format_ordinal_suffix, next_ordinal, related_location,
};
use crate::facts::WorkspaceFacts;
use crate::model::{DetectedEvidence, DetectedSubject, Rule};

pub(super) fn detect(facts: &WorkspaceFacts) -> Vec<DetectedEvidence> {
    let mut ordinals = BTreeMap::<(&str, &str, Option<&str>), usize>::new();

    facts
        .gaming
        .iter()
        .map(|item| {
            let kind_label = item.kind.label();
            let ordinal = next_ordinal(
                &mut ordinals,
                (item.path.as_str(), kind_label, item.symbol.as_deref()),
            );

            let anchor_name = item
                .symbol
                .clone()
                .unwrap_or_else(|| format!("{kind_label}#{ordinal}"));
            let entity_key = match &item.symbol {
                Some(symbol) => format_ordinal_suffix(
                    &format!("anti_gaming:{kind_label}:{}:{symbol}", item.path),
                    ordinal,
                ),
                None => format!("anti_gaming:{kind_label}:{}:#{ordinal}", item.path),
            };
            let subject = if let Some(symbol) = &item.symbol {
                DetectedSubject::symbol(
                    "function",
                    symbol,
                    Some(format_ordinal_suffix(kind_label, ordinal)),
                )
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
                .with_related_locations(vec![related_location(
                    &item.path,
                    item.line,
                    Some(anchor_name),
                    Some(entity_key),
                )]),
            )
        })
        .collect()
}
