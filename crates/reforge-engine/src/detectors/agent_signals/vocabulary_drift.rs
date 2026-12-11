use std::collections::BTreeSet;

use crate::detectors::facts::{VocabularySet, WorkspaceFacts};
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, RelatedLocation, Rule};

const MIN_SHARED_TOKENS: usize = 3;
const MIN_JACCARD_OVERLAP: f64 = 0.50;
const MIN_GROUP_FILES: usize = 2;

pub(super) fn detect(facts: &WorkspaceFacts) -> Vec<DetectedEvidence> {
    let mut ordered = facts.vocabularies.clone();
    ordered.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then(left.line.cmp(&right.line))
            .then(left.name.cmp(&right.name))
    });

    let mut used = vec![false; ordered.len()];
    let mut detections = Vec::new();

    for index in 0..ordered.len() {
        if used[index] {
            continue;
        }
        let cluster_indices = collect_cluster_indices(&ordered, &used, index);
        let distinct_files = cluster_indices
            .iter()
            .map(|&idx| ordered[idx].path.as_str())
            .collect::<BTreeSet<_>>();
        if distinct_files.len() < MIN_GROUP_FILES {
            continue;
        }
        for &idx in &cluster_indices {
            used[idx] = true;
        }
        let cluster = cluster_indices
            .into_iter()
            .map(|idx| &ordered[idx])
            .collect::<Vec<_>>();
        detections.push(build_detection(&cluster, distinct_files.len()));
    }

    detections
}

fn collect_cluster_indices(
    ordered: &[VocabularySet],
    used: &[bool],
    seed_index: usize,
) -> Vec<usize> {
    let seed = &ordered[seed_index];
    let mut group = vec![seed_index];
    for (candidate_index, candidate) in ordered.iter().enumerate().skip(seed_index + 1) {
        if used[candidate_index] || candidate.path == seed.path {
            continue;
        }
        if sets_overlap(&seed.tokens, &candidate.tokens) {
            group.push(candidate_index);
        }
    }
    group
}

fn sets_overlap(left: &BTreeSet<String>, right: &BTreeSet<String>) -> bool {
    let shared = left.intersection(right).count();
    if shared < MIN_SHARED_TOKENS {
        return false;
    }
    let union = left.union(right).count();
    if union == 0 {
        return false;
    }
    (shared as f64 / union as f64) >= MIN_JACCARD_OVERLAP
}

fn build_detection(cluster: &[&VocabularySet], distinct_file_count: usize) -> DetectedEvidence {
    let shared = common_tokens(cluster);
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
            "{distinct_file_count} files define overlapping string vocabularies ({} shared tokens: {})",
            shared.len(),
            sample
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
        .collect::<Vec<_>>();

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

fn common_tokens(cluster: &[&VocabularySet]) -> Vec<String> {
    let mut iter = cluster.iter();
    let Some(first) = iter.next() else {
        return Vec::new();
    };
    let mut intersection = first.tokens.clone();
    for item in iter {
        intersection = intersection.intersection(&item.tokens).cloned().collect();
    }
    intersection.into_iter().collect()
}
