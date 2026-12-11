use std::path::Path;

use crate::detectors::facts::WorkspaceFacts;
use crate::detectors::similarity::SourceFile;
use crate::model::{DetectedEvidence, Rule};
use crate::scan::config::ArchitectureConfig;

mod anti_gaming;
mod contracts;
mod deviant_guard;
mod ignored_input;
mod resource_ownership;
mod vocabulary_drift;

pub(crate) const RULES: &[Rule] = &[
    Rule::VocabularyDrift,
    Rule::SplitResourceOwnership,
    Rule::IgnoredBoundaryInput,
    Rule::DeviantEntryGuard,
    Rule::AntiGaming,
    Rule::ArchitectureContract,
];

pub(crate) fn scan_agent_signals(
    root: &Path,
    sources: &[SourceFile],
    facts: &WorkspaceFacts,
    architecture: &ArchitectureConfig,
    wanted: impl Fn(Rule) -> bool,
) -> Vec<DetectedEvidence> {
    let mut detections = Vec::new();
    if wanted(Rule::VocabularyDrift) {
        detections.extend(vocabulary_drift::detect(facts));
    }
    if wanted(Rule::SplitResourceOwnership) {
        detections.extend(resource_ownership::detect(facts));
    }
    if wanted(Rule::IgnoredBoundaryInput) {
        detections.extend(ignored_input::detect(root, sources, facts));
    }
    if wanted(Rule::DeviantEntryGuard) {
        detections.extend(deviant_guard::detect(facts));
    }
    if wanted(Rule::AntiGaming) {
        detections.extend(anti_gaming::detect(facts));
    }
    if wanted(Rule::ArchitectureContract) && !architecture.is_empty() {
        detections.extend(contracts::detect(root, sources, facts, architecture));
    }

    detections.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then(left.path.cmp(&right.path))
            .then(left.line.cmp(&right.line))
            .then(left.message.cmp(&right.message))
    });
    detections
}
