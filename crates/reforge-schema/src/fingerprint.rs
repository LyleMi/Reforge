use sha2::{Digest, Sha256};

use crate::{Evidence, FlowWitness, Issue, IssueKind, Location, Measurement, Subject};

pub fn issue_id(family: &str, subject: &Subject) -> String {
    stable_id("ri7", [family, &subject.identity()])
}

pub fn evidence_id(rule: &str, semantic_anchor: &str) -> String {
    stable_id("re7", [rule, semantic_anchor])
}

pub fn content_fingerprint(issue: &Issue) -> String {
    let mut digest = Sha256::new();
    let kind = match issue.kind {
        IssueKind::Advisory => "advisory",
        IssueKind::Policy => "policy",
    };
    for part in [
        kind,
        &issue.analysis,
        &issue.family,
        &issue.subject.identity(),
    ] {
        hash_part(&mut digest, part);
    }
    for evidence in &issue.evidence {
        hash_evidence(&mut digest, evidence);
    }
    finish_id("rc7", digest)
}

fn hash_evidence(digest: &mut Sha256, evidence: &Evidence) {
    hash_part(digest, &evidence.id);
    hash_part(digest, &format!("message:{}", evidence.message));
    hash_locations(digest, &evidence.locations);
    hash_measurements(digest, &evidence.measurements);
    if let Some(witness) = &evidence.witness {
        hash_witness(digest, witness);
    }
}

fn hash_locations(digest: &mut Sha256, locations: &[Location]) {
    let mut normalized = locations
        .iter()
        .map(|location| {
            (
                canonical_path(&location.path),
                location.symbol.as_deref().unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    normalized.sort();
    for (path, symbol) in normalized {
        hash_part(digest, &format!("location:{path}:{symbol}"));
    }
}

fn hash_measurements(digest: &mut Sha256, measurements: &[Measurement]) {
    let mut ordered = measurements.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then(left.unit.cmp(&right.unit))
            .then(left.value.total_cmp(&right.value))
            .then_with(|| {
                left.threshold
                    .unwrap_or(f64::NAN)
                    .total_cmp(&right.threshold.unwrap_or(f64::NAN))
            })
    });
    for measurement in ordered {
        let threshold = measurement
            .threshold
            .map(|value| value.to_string())
            .unwrap_or_default();
        hash_part(
            digest,
            &format!(
                "measurement:{}:{}:{threshold}:{}",
                measurement.name, measurement.value, measurement.unit
            ),
        );
    }
}

fn hash_witness(digest: &mut Sha256, witness: &FlowWitness) {
    hash_part(
        digest,
        &format!(
            "flow:{}:{}:{}:{}:{}:{}",
            canonical_path(&witness.source.path),
            witness.source.symbol,
            canonical_path(&witness.sink.path),
            witness.sink.symbol,
            witness.function_hops,
            witness.module_hops
        ),
    );
    for step in &witness.ordered_steps {
        hash_part(
            digest,
            &format!(
                "step:{}:{}:{}:{:?}",
                canonical_path(&step.path),
                step.symbol,
                step.operation,
                step.resolution
            ),
        );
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
    digest.update(part.as_bytes());
    digest.update([0]);
}

fn finish_id(prefix: &str, digest: Sha256) -> String {
    let hash = hex::encode(digest.finalize());
    format!("{prefix}-{}", &hash[..20])
}

pub(crate) fn canonical_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    if normalized.is_empty() {
        return String::new();
    }
    let is_abs = normalized.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        push_canonical_segment(&mut parts, part, is_abs);
    }
    format_canonical_parts(&parts, is_abs)
}

fn push_canonical_segment<'a>(parts: &mut Vec<&'a str>, part: &'a str, is_abs: bool) {
    match part {
        "" | "." => {}
        ".." => {
            if parts.last().is_some_and(|last| *last != "..") {
                parts.pop();
            } else if !is_abs {
                parts.push("..");
            }
        }
        other => parts.push(other),
    }
}

fn format_canonical_parts(parts: &[&str], is_abs: bool) -> String {
    match (is_abs, parts.is_empty()) {
        (true, true) => "/".into(),
        (true, false) => format!("/{}", parts.join("/")),
        (false, true) => ".".into(),
        (false, false) => parts.join("/"),
    }
}
