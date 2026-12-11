use std::collections::{BTreeMap, BTreeSet};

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
        if access.kind == ResourceKind::EnvVar {
            continue;
        }
        by_resource
            .entry((access.kind, access.name.clone()))
            .or_default()
            .push(access);
    }

    let mut detections = Vec::new();
    for ((kind, name), accesses) in by_resource {
        if let Some(detection) = check_split_writers(kind, &name, &accesses) {
            detections.push(detection);
            continue;
        }
        if kind == ResourceKind::StateFile
            && let Some(detection) = check_split_state_readers(&name, &accesses)
        {
            detections.push(detection);
        }
    }
    detections
}

fn check_split_writers(
    kind: ResourceKind,
    name: &str,
    accesses: &[&ResourceAccess],
) -> Option<DetectedEvidence> {
    let mut by_file = BTreeMap::<&str, Vec<usize>>::new();
    for access in accesses.iter().filter(|a| a.access == AccessMode::Write) {
        by_file
            .entry(access.path.as_str())
            .or_default()
            .push(access.line);
    }
    if by_file.len() < MIN_SPLIT_WRITER_FILES {
        return None;
    }
    let buckets = by_file
        .keys()
        .map(|path| module_bucket(path))
        .collect::<BTreeSet<_>>();
    // Require cross-bucket writes or >= 3 distinct writer files to avoid flagging tight sibling helpers.
    if buckets.len() < 2 && by_file.len() < 3 {
        return None;
    }

    let mut ranked = by_file
        .into_iter()
        .map(|(path, mut lines)| {
            lines.sort_unstable();
            (path, lines.len(), lines[0])
        })
        .collect::<Vec<_>>();
    // Sort heaviest writer first so reuse hints point to the primary owner.
    ranked.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(right.0)));

    let resource_id = format!("{}:{}", kind.prefix(), name);
    let primary = ranked[0];
    let related = ranked
        .iter()
        .map(|(path, _, line)| RelatedLocation {
            path: (*path).to_string(),
            line: *line,
            name: Some(resource_id.clone()),
            entity_key: Some(format!("resource_write:{resource_id}:{path}")),
        })
        .collect::<Vec<_>>();

    Some(DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::SplitResourceOwnership,
            primary.0.to_string(),
            Some(primary.2),
            format!(
                "resource `{resource_id}` is written directly from {} files across {} module areas",
                ranked.len(),
                buckets.len()
            ),
            vec![DetectedMeasurement::threshold(
                MetricId::GroupSize,
                ranked.len(),
                MIN_SPLIT_WRITER_FILES,
                "writer files",
            )],
        )
        .with_related_locations(related)
        .with_group_subject(),
    ))
}

fn check_split_state_readers(name: &str, accesses: &[&ResourceAccess]) -> Option<DetectedEvidence> {
    let mut by_file = BTreeMap::<&str, Vec<usize>>::new();
    for access in accesses.iter().filter(|a| a.access == AccessMode::Read) {
        by_file
            .entry(access.path.as_str())
            .or_default()
            .push(access.line);
    }
    let buckets = by_file
        .keys()
        .map(|path| module_bucket(path))
        .collect::<BTreeSet<_>>();
    if buckets.len() < MIN_SPLIT_READER_BUCKETS {
        return None;
    }

    let mut ranked = by_file
        .into_iter()
        .map(|(path, mut lines)| {
            lines.sort_unstable();
            (path, lines.len(), lines[0])
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(right.0)));

    let resource_id = format!("file:{name}");
    let primary = ranked[0];
    let related = ranked
        .iter()
        .map(|(path, _, line)| RelatedLocation {
            path: (*path).to_string(),
            line: *line,
            name: Some(resource_id.clone()),
            entity_key: Some(format!("resource_read:{resource_id}:{path}")),
        })
        .collect::<Vec<_>>();

    Some(DetectedEvidence::from(
        DetectedEvidenceInput::new(
            Rule::SplitResourceOwnership,
            primary.0.to_string(),
            Some(primary.2),
            format!(
                "state file `{name}` is parsed directly across {} files in {} module areas",
                ranked.len(),
                buckets.len()
            ),
            vec![DetectedMeasurement::threshold(
                MetricId::GroupSize,
                buckets.len(),
                MIN_SPLIT_READER_BUCKETS,
                "module areas",
            )],
        )
        .with_related_locations(related)
        .with_group_subject(),
    ))
}
