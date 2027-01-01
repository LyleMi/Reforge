use sha2::{Digest, Sha256};

use crate::path::canonical_path_cow;
use crate::{Evidence, Issue, Location, Measurement, Subject, ThresholdComparison};

pub(crate) const ISSUE_ID_PREFIX: &str = "ri7";
pub(crate) const EVIDENCE_ID_PREFIX: &str = "re7";
pub(crate) const CONTENT_ID_PREFIX: &str = "rc7";

pub fn normalize_zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

pub fn issue_id(family: &str, subject: &Subject) -> String {
    stable_id(ISSUE_ID_PREFIX, [family, &subject.identity()])
}

pub fn evidence_id(rule: &str, semantic_anchor: &str) -> String {
    stable_id(EVIDENCE_ID_PREFIX, [rule, semantic_anchor])
}

pub fn content_fingerprint(issue: &Issue) -> String {
    let mut digest = Sha256::new();
    for part in [
        issue.kind.as_str(),
        &issue.analysis,
        &issue.family,
        &issue.subject.identity(),
    ] {
        hash_part(&mut digest, part);
    }
    let mut ordered_evidence = issue.evidence.iter().collect::<Vec<_>>();
    ordered_evidence.sort_by(|left, right| {
        left.id
            .cmp(&right.id)
            .then_with(|| left.rule.cmp(&right.rule))
            .then_with(|| left.message.cmp(&right.message))
            .then_with(|| evidence_digest(left).cmp(&evidence_digest(right)))
    });
    for evidence in ordered_evidence {
        hash_evidence(&mut digest, evidence);
    }
    finish_id(CONTENT_ID_PREFIX, digest)
}

pub(crate) fn evidence_digest(evidence: &Evidence) -> [u8; 32] {
    let mut digest = Sha256::new();
    hash_evidence(&mut digest, evidence);
    digest.finalize().into()
}

fn hash_evidence(digest: &mut Sha256, evidence: &Evidence) {
    hash_part(digest, &evidence.id);
    hash_part(digest, &evidence.rule);
    hash_part(digest, "message");
    hash_part(digest, &evidence.message);
    hash_locations(digest, &evidence.locations);
    hash_measurements(digest, &evidence.measurements);
}

fn hash_locations(digest: &mut Sha256, locations: &[Location]) {
    let mut normalized = locations
        .iter()
        .map(|location| {
            (
                canonical_path_cow(&location.path),
                location.symbol.as_deref().unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    normalized.sort();
    for (path, symbol) in normalized {
        hash_part(digest, "location");
        hash_part(digest, &path);
        hash_part(digest, symbol);
    }
}

fn hash_measurements(digest: &mut Sha256, measurements: &[Measurement]) {
    let mut ordered = measurements.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| left.cmp_canonical(right));
    for measurement in ordered {
        hash_part(digest, "measurement");
        hash_part(digest, &measurement.name);
        hash_part(digest, &normalize_zero(measurement.value).to_string());
        match measurement.threshold {
            Some(value) => {
                hash_part(digest, "some");
                hash_part(digest, &normalize_zero(value).to_string());
            }
            None => hash_part(digest, "none"),
        }
        hash_part(
            digest,
            measurement
                .comparison
                .map_or("", ThresholdComparison::as_str),
        );
        hash_part(digest, &measurement.unit);
    }
}

pub(crate) fn stable_id(prefix: &str, parts: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        hash_part(&mut digest, part.as_ref());
    }
    finish_id(prefix, digest)
}

fn hash_part(digest: &mut Sha256, part: &str) {
    digest.update((part.len() as u64).to_le_bytes());
    digest.update(part.as_bytes());
    digest.update([0]);
}

fn finish_id(prefix: &str, digest: Sha256) -> String {
    let hash = hex::encode(digest.finalize());
    format!("{prefix}-{}", &hash[..20])
}
