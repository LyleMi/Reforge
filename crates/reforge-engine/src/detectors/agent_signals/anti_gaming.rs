use crate::detectors::facts::WorkspaceFacts;
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::model::{DetectedEvidence, RelatedLocation, Rule};

pub(super) fn detect(facts: &WorkspaceFacts) -> Vec<DetectedEvidence> {
    facts
        .gaming
        .iter()
        .map(|item| {
            let anchor_name = item
                .symbol
                .clone()
                .unwrap_or_else(|| format!("{}:L{}", item.kind.label(), item.line));
            let input = DetectedEvidenceInput::new(
                Rule::AntiGaming,
                item.path.clone(),
                Some(item.line),
                format!("[{}] {}", item.kind.label(), item.message),
                Vec::new(),
            )
            .with_related_locations(vec![RelatedLocation {
                path: item.path.clone(),
                line: item.line,
                name: Some(anchor_name.clone()),
                entity_key: Some(format!(
                    "anti_gaming:{}:{}:{}",
                    item.kind.label(),
                    item.path,
                    item.line
                )),
            }]);

            if let Some(symbol) = &item.symbol {
                DetectedEvidence::from(input.with_symbol_subject(
                    "function",
                    symbol,
                    Some(item.kind.label().to_string()),
                ))
            } else {
                DetectedEvidence::from(input.with_symbol_subject(
                    item.kind.label(),
                    &anchor_name,
                    None,
                ))
            }
        })
        .collect()
}
