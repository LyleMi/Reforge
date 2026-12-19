use std::collections::BTreeSet;

use crate::detectors::facts::vocabulary::{cluster_vocabularies, common_vocab_tokens};
use crate::detectors::facts::{VocabularySet, WorkspaceFacts};
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, RelatedLocation, Rule};

const MIN_GROUP_FILES: usize = 2;

pub(super) fn detect(facts: &WorkspaceFacts) -> Vec<DetectedEvidence> {
    cluster_vocabularies(&facts.vocabularies)
        .into_iter()
        .filter_map(|cluster| {
            let distinct_files = cluster
                .iter()
                .map(|member| member.path.as_str())
                .collect::<BTreeSet<_>>()
                .len();
            (distinct_files >= MIN_GROUP_FILES).then(|| build_detection(&cluster, distinct_files))
        })
        .collect()
}

fn build_detection(cluster: &[&VocabularySet], distinct_file_count: usize) -> DetectedEvidence {
    let shared = common_vocab_tokens(cluster);
    let message = if shared.is_empty() {
        format!("{distinct_file_count} files define overlapping string vocabularies")
    } else {
        let sample = shared
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{distinct_file_count} files define overlapping string vocabularies ({} shared tokens: {sample})",
            shared.len()
        )
    };
    let first = cluster[0];
    let related = cluster
        .iter()
        .map(|member| RelatedLocation {
            path: member.path.clone(),
            line: member.line,
            name: Some(member.name.clone()),
            entity_key: Some(format!(
                "vocab:{}:{}:{}",
                member.path, member.line, member.name
            )),
        })
        .collect();

    DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::VocabularyDrift,
            first.path.clone(),
            Some(first.line),
            message,
            vec![DetectedMeasurement::threshold(
                MetricId::GroupSize,
                distinct_file_count,
                MIN_GROUP_FILES,
                "files",
            )],
        )
        .with_related_locations(related)
        .with_group_subject(),
    )
}
