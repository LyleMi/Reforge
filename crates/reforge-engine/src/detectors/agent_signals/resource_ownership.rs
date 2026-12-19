use std::collections::{BTreeMap, BTreeSet};

use crate::detectors::facts::resources::{is_split_state_readers, is_split_writers};
use crate::detectors::facts::{
    AccessMode, ResourceAccess, ResourceKind, WorkspaceFacts, module_bucket,
};
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, RelatedLocation, Rule};

const MIN_SPLIT_WRITER_FILES: usize = 2;
const MIN_SPLIT_READER_BUCKETS: usize = 3;

pub(super) fn detect(facts: &WorkspaceFacts) -> Vec<DetectedEvidence> {
    let mut by_resource = BTreeMap::<(ResourceKind, String), Vec<&ResourceAccess>>::new();
    for access in &facts.resources {
        if access.kind != ResourceKind::EnvVar {
            by_resource
                .entry((access.kind, access.name.clone()))
                .or_default()
                .push(access);
        }
    }

    let mut detections = Vec::new();
    for ((kind, name), accesses) in by_resource {
        if let Some(detection) = check_split_writers(kind, &name, &accesses) {
            detections.push(detection);
        } else if kind == ResourceKind::StateFile
            && let Some(detection) = check_split_state_readers(&name, &accesses)
        {
            detections.push(detection);
        }
    }
    detections
}

fn rank_accesses<'a>(
    accesses: &[&'a ResourceAccess],
    mode: AccessMode,
) -> (Vec<(&'a str, usize, usize)>, usize) {
    let mut by_file = BTreeMap::<&'a str, Vec<usize>>::new();
    for access in accesses.iter().filter(|a| a.access == mode) {
        by_file
            .entry(access.path.as_str())
            .or_default()
            .push(access.line);
    }
    let buckets = by_file
        .keys()
        .map(|path| module_bucket(path))
        .collect::<BTreeSet<_>>()
        .len();
    let mut ranked = by_file
        .into_iter()
        .map(|(path, mut lines)| {
            lines.sort_unstable();
            (path, lines.len(), lines[0])
        })
        .collect::<Vec<_>>();
    // Sort heaviest accessor first so reuse hints point to the primary owner.
    ranked.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(right.0)));
    (ranked, buckets)
}

fn build_split_detection(
    ranked: &[(&str, usize, usize)],
    resource_id: &str,
    entity_prefix: &str,
    message: String,
    measurement: DetectedMeasurement,
) -> DetectedEvidence {
    let primary = ranked[0];
    let related = ranked
        .iter()
        .map(|(path, _, line)| RelatedLocation {
            path: (*path).to_string(),
            line: *line,
            name: Some(resource_id.to_string()),
            entity_key: Some(format!("{entity_prefix}:{resource_id}:{path}")),
        })
        .collect();
    DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::SplitResourceOwnership,
            primary.0.to_string(),
            Some(primary.2),
            message,
            vec![measurement],
        )
        .with_related_locations(related)
        .with_group_subject(),
    )
}

fn check_split_writers(
    kind: ResourceKind,
    name: &str,
    accesses: &[&ResourceAccess],
) -> Option<DetectedEvidence> {
    let (ranked, buckets) = rank_accesses(accesses, AccessMode::Write);
    // Require cross-bucket writes or >= 3 distinct writer files to avoid flagging tight sibling helpers.
    if !is_split_writers(ranked.len(), buckets) {
        return None;
    }
    let resource_id = format!("{}:{}", kind.prefix(), name);
    Some(build_split_detection(
        &ranked,
        &resource_id,
        "resource_write",
        format!(
            "resource `{resource_id}` is written directly from {} files across {buckets} module areas",
            ranked.len(),
        ),
        DetectedMeasurement::threshold(
            MetricId::GroupSize,
            ranked.len(),
            MIN_SPLIT_WRITER_FILES,
            "writer files",
        ),
    ))
}

fn check_split_state_readers(name: &str, accesses: &[&ResourceAccess]) -> Option<DetectedEvidence> {
    let (ranked, buckets) = rank_accesses(accesses, AccessMode::Read);
    if !is_split_state_readers(buckets) {
        return None;
    }
    let resource_id = format!("file:{name}");
    Some(build_split_detection(
        &ranked,
        &resource_id,
        "resource_read",
        format!(
            "state file `{name}` is parsed directly across {} files in {buckets} module areas",
            ranked.len(),
        ),
        DetectedMeasurement::threshold(
            MetricId::GroupSize,
            buckets,
            MIN_SPLIT_READER_BUCKETS,
            "module areas",
        ),
    ))
}
