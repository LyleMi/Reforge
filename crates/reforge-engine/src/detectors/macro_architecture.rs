use std::path::Path;

use crate::index::ParsedSourceFile;
use crate::model::{DependencyGraphSnapshot, DetectedEvidence, Rule};

mod ast_helpers;
mod fragmentation;

pub(crate) const RULES: &[Rule] = &[Rule::ArtificialFragmentation];

pub(crate) fn scan_macro_architecture(
    root: &Path,
    parsed: &[ParsedSourceFile],
    dep_graph: &DependencyGraphSnapshot,
    wanted: impl Fn(Rule) -> bool,
) -> Vec<DetectedEvidence> {
    let mut detections = Vec::new();
    if wanted(Rule::ArtificialFragmentation) {
        detections.extend(fragmentation::detect(root, parsed, dep_graph));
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
