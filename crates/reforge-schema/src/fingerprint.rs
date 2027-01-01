use std::borrow::Cow;

use sha2::{Digest, Sha256};

use crate::issue::normalize_zero;
use crate::{Evidence, Issue, Location, Measurement, Subject, ThresholdComparison};

pub fn issue_id(family: &str, subject: &Subject) -> String {
    stable_id("ri7", [family, &subject.identity()])
}

pub fn evidence_id(rule: &str, semantic_anchor: &str) -> String {
    stable_id("re7", [rule, semantic_anchor])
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
    finish_id("rc7", digest)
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
                canonical_path(&location.path),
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

pub fn canonical_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    if normalized.is_empty() {
        return String::new();
    }
    let normalized = strip_windows_verbatim_prefix(&normalized);
    let (prefix, rest, is_abs) = split_canonical_root(&normalized);
    if prefix == "//?" {
        return format!("//?/{rest}");
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        push_canonical_segment(&mut parts, part, is_abs);
    }
    format_canonical_parts(prefix, &parts, is_abs)
}

fn strip_windows_verbatim_prefix(normalized: &str) -> Cow<'_, str> {
    let Some(rest) = normalized.strip_prefix("//?/") else {
        return Cow::Borrowed(normalized);
    };
    let bytes = rest.as_bytes();
    if bytes.len() >= 4 && bytes[..3].eq_ignore_ascii_case(b"UNC") && bytes[3] == b'/' {
        let after_unc = &rest[4..];
        let mut segs = after_unc.splitn(3, '/');
        if matches!(
            (segs.next(), segs.next()),
            (Some(s), Some(sh)) if !s.is_empty() && s != "?" && s != "." && !sh.is_empty()
        ) {
            return Cow::Owned(format!("//{after_unc}"));
        }
        return Cow::Borrowed(normalized);
    }
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        return Cow::Borrowed(rest);
    }
    Cow::Borrowed(normalized)
}

fn split_canonical_root(normalized: &str) -> (&str, &str, bool) {
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let is_abs = bytes.get(2) == Some(&b'/');
        let rest = if is_abs {
            &normalized[3..]
        } else {
            &normalized[2..]
        };
        return (&normalized[..2], rest, is_abs);
    }
    if let Some(after_unc) = normalized.strip_prefix("//") {
        let mut segments = after_unc.splitn(3, '/');
        if let Some(server) = segments.next()
            && !server.is_empty()
        {
            if server == "?" || server == "." {
                let prefix_len = 2 + server.len();
                let rest = normalized.get(prefix_len + 1..).unwrap_or("");
                return (&normalized[..prefix_len], rest, true);
            }
            if let Some(share) = segments.next() {
                if !share.is_empty() {
                    let prefix_len = 2 + server.len() + 1 + share.len();
                    let rest = segments.next().unwrap_or("");
                    return (&normalized[..prefix_len], rest, true);
                }
                if let Some(tail) = segments.next() {
                    let prefix_len = 2 + server.len() + 1;
                    return (&normalized[..prefix_len], tail, true);
                }
            }
            let prefix_len = 2 + server.len();
            return (&normalized[..prefix_len], "", true);
        }
    }
    if let Some(rest) = normalized.strip_prefix('/') {
        return ("/", rest, true);
    }
    ("", normalized, false)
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

fn format_canonical_parts(prefix: &str, parts: &[&str], is_abs: bool) -> String {
    if prefix == "/" {
        return if parts.is_empty() {
            "/".into()
        } else {
            format!("/{}", parts.join("/"))
        };
    }
    if !prefix.is_empty() {
        return match (is_abs, parts.is_empty()) {
            (true, true) => format!("{prefix}/"),
            (true, false) => format!("{prefix}/{}", parts.join("/")),
            (false, true) => prefix.to_owned(),
            (false, false) => format!("{prefix}{}", parts.join("/")),
        };
    }
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}
