use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::evidence_analysis::DetectedEvidenceInput;
use crate::lang::LanguageFamily;
use crate::model::{DetectedEvidence, DetectedMeasurement, RelatedLocation, Rule};

use super::analysis::{
    PARALLEL_CAPABILITY_WORDS, PARALLEL_STOP_WORDS, SHADOW_HELPER_WORDS, SHADOW_STOP_WORDS,
    concept_key, field_overlap, parallel_implementation_message, related_location,
    shadowed_abstraction_message, shared_fields,
};
use super::{
    BypassKind, ConceptDriftOptions, FunctionSignal, GenericDirectory, Occurrence,
    OccurrenceGroupSpec, TypeShape,
};

pub(super) fn parallel_implementation_detections(
    functions: &[FunctionSignal],
    _options: &ConceptDriftOptions,
) -> Vec<DetectedEvidence> {
    let threshold = 3;
    let mut groups = BTreeMap::<(Option<LanguageFamily>, String), Vec<Occurrence>>::new();

    for function in functions.iter().filter(|function| !function.is_test) {
        if !function
            .words
            .iter()
            .any(|word| PARALLEL_CAPABILITY_WORDS.contains(&word.as_str()))
        {
            continue;
        }

        let key = concept_key(&function.words, PARALLEL_STOP_WORDS, 4);
        if key.split(' ').count() < 2 {
            continue;
        }
        groups
            .entry((function.language, key))
            .or_default()
            .push(function.occurrence.clone());
    }

    groups_to_detections(
        groups.into_iter().map(|((_, key), group)| (key, group)),
        OccurrenceGroupSpec {
            threshold,
            min_unique_files: 2,
            kind: Rule::ParallelImplementation,
            message: parallel_implementation_message,
            unit: "occurrences",
            dedup_by_name: true,
        },
    )
}

pub(super) fn shadowed_abstraction_detections(
    functions: &[FunctionSignal],
    _options: &ConceptDriftOptions,
) -> Vec<DetectedEvidence> {
    let mut shared_groups = BTreeMap::<(Option<LanguageFamily>, String), Vec<Occurrence>>::new();
    let mut local_shadows = BTreeMap::<(Option<LanguageFamily>, String), Vec<Occurrence>>::new();

    for function in functions.iter().filter(|function| !function.is_test) {
        let is_shared_file = function
            .file_words
            .iter()
            .any(|word| SHADOW_HELPER_WORDS.contains(&word.as_str()));
        let key = concept_key(&function.words, SHADOW_STOP_WORDS, 3);
        if key.is_empty() {
            continue;
        }
        if is_shared_file {
            shared_groups
                .entry((function.language, key))
                .or_default()
                .push(function.occurrence.clone());
        } else if key.split(' ').count() >= 2 {
            local_shadows
                .entry((function.language, key))
                .or_default()
                .push(function.occurrence.clone());
        }
    }

    let mut true_shadow_groups = Vec::new();
    let mut helper_only_groups = Vec::new();
    for ((lang, key), mut shared_occurrences) in shared_groups {
        if let Some(shadows) = local_shadows.remove(&(lang, key.clone())) {
            shared_occurrences.extend(shadows);
            true_shadow_groups.push((key, shared_occurrences));
        } else {
            helper_only_groups.push((key, shared_occurrences));
        }
    }

    let mut detections = groups_to_detections(
        true_shadow_groups,
        OccurrenceGroupSpec {
            threshold: 2,
            min_unique_files: 2,
            kind: Rule::ShadowedAbstraction,
            message: shadowed_abstraction_message,
            unit: "occurrences",
            dedup_by_name: true,
        },
    );
    detections.extend(groups_to_detections(
        helper_only_groups,
        OccurrenceGroupSpec {
            threshold: 3,
            min_unique_files: 2,
            kind: Rule::ShadowedAbstraction,
            message: shadowed_abstraction_message,
            unit: "occurrences",
            dedup_by_name: true,
        },
    ));
    detections
}

pub(super) fn duplicate_type_shape_detections(
    shapes: &[TypeShape],
    options: &ConceptDriftOptions,
) -> Vec<DetectedEvidence> {
    let threshold = options.min_data_shape_occurrences.max(2);
    let mut ordered = shapes.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        left.occurrence
            .path
            .cmp(&right.occurrence.path)
            .then(left.occurrence.line.cmp(&right.occurrence.line))
    });

    let mut used = vec![false; ordered.len()];
    let mut detections = Vec::new();

    for index in 0..ordered.len() {
        if used[index] {
            continue;
        }

        let indices = similar_shape_indices(&ordered, &used, index);
        let group = indices.iter().map(|&i| ordered[i]).collect::<Vec<_>>();
        let unique_files = group
            .iter()
            .map(|shape| shape.occurrence.path.as_str())
            .collect::<BTreeSet<_>>()
            .len();
        if group.len() < threshold || unique_files < 2 {
            continue;
        }

        for i in indices {
            used[i] = true;
        }
        detections.push(duplicate_shape_detection(&group, threshold));
    }

    detections
}

fn similar_shape_indices(ordered: &[&TypeShape], used: &[bool], index: usize) -> Vec<usize> {
    let mut indices = vec![index];
    for candidate_index in index + 1..ordered.len() {
        if !used[candidate_index]
            && field_overlap(&ordered[index].fields, &ordered[candidate_index].fields) >= 0.75
        {
            indices.push(candidate_index);
        }
    }
    indices
}

fn duplicate_shape_detection(group: &[&TypeShape], threshold: usize) -> DetectedEvidence {
    let fields = shared_fields(group);
    let representative = &group[0].occurrence;
    crate::model::DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::DuplicateTypeShape,
            representative.path.clone(),
            Some(representative.line),
            format!(
                "{} type shapes share fields: {}",
                group.len(),
                fields.into_iter().take(6).collect::<Vec<_>>().join(", ")
            ),
            vec![DetectedMeasurement::threshold(
                crate::model::MetricId::GroupSize,
                group.len(),
                threshold,
                "type shapes",
            )],
        )
        .with_related_locations(
            group
                .iter()
                .map(|shape| related_location(&shape.occurrence))
                .collect(),
        )
        .with_group_subject(),
    )
}

pub(super) fn generic_bucket_detections(
    directories: &BTreeMap<PathBuf, GenericDirectory>,
    generic_files: &[(String, Occurrence)],
    options: &ConceptDriftOptions,
) -> Vec<DetectedEvidence> {
    let mut detections = Vec::new();
    let concept_threshold = (options.max_dir_files / 4).clamp(4, 12);

    for directory in directories.values() {
        if directory.files.len() < 4 || directory.concepts.len() < concept_threshold {
            continue;
        }

        detections.push(crate::model::DetectedEvidence::from(
            DetectedEvidenceInput::new(
                Rule::GenericBucketDrift,
                directory.display_path.clone(),
                None,
                format!(
                    "generic bucket mixes {} source concepts across {} files",
                    directory.concepts.len(),
                    directory.files.len()
                ),
                vec![DetectedMeasurement::threshold(
                    crate::model::MetricId::GroupSize,
                    directory.concepts.len(),
                    concept_threshold,
                    "concepts",
                )],
            )
            .with_related_locations(
                directory
                    .files
                    .iter()
                    .map(|path| RelatedLocation {
                        path: path.clone(),
                        line: 1,
                        name: None,
                        entity_key: None,
                    })
                    .collect(),
            )
            .with_directory_subject(),
        ));
    }

    let generic_file_threshold = concept_threshold.max(18);
    for (concepts, occurrence) in generic_files {
        let concept_count = concepts.split(", ").count();
        if concept_count < generic_file_threshold {
            continue;
        }

        detections.push(crate::model::DetectedEvidence::from(
            DetectedEvidenceInput::new(
                Rule::GenericBucketDrift,
                occurrence.path.clone(),
                Some(occurrence.line),
                format!("generic file accumulates unrelated concepts: {concepts}"),
                vec![DetectedMeasurement::threshold(
                    crate::model::MetricId::GroupSize,
                    concept_count,
                    generic_file_threshold,
                    "concepts",
                )],
            )
            .with_related_locations(vec![related_location(occurrence)])
            .with_file_subject(),
        ));
    }

    detections
}
pub(super) fn adapter_boundary_bypass_detections(
    bypasses: &BTreeMap<BypassKind, Vec<Occurrence>>,
) -> Vec<DetectedEvidence> {
    groups_to_detections(
        bypasses
            .iter()
            .map(|(kind, items)| (kind.label().to_string(), items.clone())),
        OccurrenceGroupSpec {
            threshold: 4,
            min_unique_files: 3,
            kind: Rule::AdapterBoundaryBypass,
            message: |label, count| {
                format!("{count} direct {label} calls bypass existing boundary files")
            },
            unit: "bypasses",
            dedup_by_name: false,
        },
    )
}

pub(super) fn stale_compatibility_path_detections(
    paths: &BTreeMap<String, Vec<Occurrence>>,
) -> Vec<DetectedEvidence> {
    groups_to_detections(
        paths
            .iter()
            .map(|(path, items)| (path.clone(), items.clone())),
        OccurrenceGroupSpec {
            threshold: 3,
            min_unique_files: 1,
            kind: Rule::StaleCompatibilityPath,
            message: |_, count| {
                format!(
                    "compatibility path has {count} markers without a clear sunset or migration boundary"
                )
            },
            unit: "markers",
            dedup_by_name: false,
        },
    )
}

pub(super) fn group_occurrences(
    occurrences: Vec<(String, Occurrence)>,
    spec: OccurrenceGroupSpec,
) -> Vec<DetectedEvidence> {
    let mut groups = BTreeMap::<String, Vec<Occurrence>>::new();
    for (key, occurrence) in occurrences {
        groups.entry(key).or_default().push(occurrence);
    }

    groups_to_detections(groups, spec)
}

fn groups_to_detections(
    groups: impl IntoIterator<Item = (String, Vec<Occurrence>)>,
    spec: OccurrenceGroupSpec,
) -> Vec<DetectedEvidence> {
    let mut detections = Vec::new();

    for (key, mut group) in groups {
        group.sort_by(|left, right| left.path.cmp(&right.path).then(left.line.cmp(&right.line)));
        group.dedup_by(|left, right| {
            left.path == right.path
                && left.line == right.line
                && (!spec.dedup_by_name || left.name == right.name)
        });

        let unique_files = group
            .iter()
            .map(|occurrence| occurrence.path.as_str())
            .collect::<BTreeSet<_>>()
            .len();
        if group.len() < spec.threshold || unique_files < spec.min_unique_files {
            continue;
        }

        let representative = &group[0];
        detections.push(crate::model::DetectedEvidence::from(
            DetectedEvidenceInput::new(
                spec.kind,
                representative.path.clone(),
                Some(representative.line),
                (spec.message)(&key, group.len()),
                vec![DetectedMeasurement::threshold(
                    crate::model::MetricId::GroupSize,
                    group.len(),
                    spec.threshold,
                    spec.unit,
                )],
            )
            .with_related_locations(group.iter().map(related_location).collect())
            .with_group_subject(),
        ));
    }

    detections
}
