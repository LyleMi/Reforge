use std::collections::BTreeMap;

use reforge_schema::{Evidence, Issue, Location, Measurement, Subject};

use crate::api::config::{Config, owner_selected};
use crate::model::{DetectedEvidence, IssueFamily, Rule, RunResult};

use super::coverage::language_for_path;

pub(super) fn selected_detections<'a>(
    run: &'a RunResult,
    config: &Config,
) -> Vec<&'a DetectedEvidence> {
    let mut selected: Vec<_> = run
        .detected_evidence
        .iter()
        .filter(|det| {
            owner_selected(&config.enabled, det.kind) && {
                let rule = crate::manifest::rule_spec(det.kind);
                config.rule_enabled(&rule.rule, rule.default_enabled)
            }
        })
        .collect();
    sort_detections_in_place(&mut selected);
    selected
}

pub(super) fn aggregate_issues(detections: &[&DetectedEvidence], config: &Config) -> Vec<Issue> {
    let mut ordered = detections.to_vec();
    sort_detections_in_place(&mut ordered);
    let mut seen_rule_anchors = BTreeMap::<(&'static str, &str), usize>::new();
    let mut grouped = BTreeMap::<
        (String, Subject),
        (
            reforge_schema::IssueKind,
            String,
            IssueFamily,
            Vec<Evidence>,
        ),
    >::new();

    for detection in ordered {
        let (rule, family, issue_family) = rule_definition(detection.kind);
        let subject_anchor = detection.semantic_anchor.as_str();
        let evidence_anchor = next_unique_anchor(rule, subject_anchor, &mut seen_rule_anchors);
        let subject = candidate_subject(detection, subject_anchor).canonicalized();
        let kind = if config.rule_enforced(rule) {
            reforge_schema::IssueKind::Policy
        } else {
            reforge_schema::IssueKind::Advisory
        };
        let entry = grouped.entry((family, subject)).or_insert_with(|| {
            (
                kind,
                crate::manifest::analysis_name(detection.kind).into(),
                issue_family,
                Vec::new(),
            )
        });
        if kind == reforge_schema::IssueKind::Policy {
            entry.0 = reforge_schema::IssueKind::Policy;
        }
        entry.3.push(convert_evidence(detection, &evidence_anchor));
    }

    grouped
        .into_iter()
        .map(
            |((family, subject), (kind, analysis, issue_family, evidence))| {
                let title = format!("{}: {}", issue_family.title(), subject.display_name());
                Issue::new(reforge_schema::IssueInput {
                    kind,
                    analysis,
                    family,
                    subject,
                    title,
                    guidance: issue_family.guidance().into(),
                    evidence,
                })
            },
        )
        .collect()
}

fn sort_detections_in_place(detections: &mut [&DetectedEvidence]) {
    detections.sort_by(|l, r| {
        l.kind
            .rule_id()
            .cmp(r.kind.rule_id())
            .then(l.semantic_anchor.cmp(&r.semantic_anchor))
            .then(l.path.cmp(&r.path))
            .then(l.line.cmp(&r.line))
            .then(l.message.cmp(&r.message))
    });
}

fn next_unique_anchor<'a>(
    rule: &'static str,
    base: &'a str,
    seen: &mut BTreeMap<(&'static str, &'a str), usize>,
) -> String {
    let count = seen.entry((rule, base)).or_insert(0);
    *count += 1;
    if *count == 1 {
        base.to_string()
    } else {
        format!("{base}~{count}")
    }
}

fn candidate_subject(detection: &DetectedEvidence, anchor: &str) -> Subject {
    use crate::model::DetectedSubject as DS;
    match &detection.subject {
        DS::Repository => Subject::Repository,
        DS::Directory if is_repository_root(&detection.path) => Subject::Repository,
        DS::Directory => Subject::Directory {
            entity: reforge_schema::EntityRef::new(anchor, detection.path.clone(), None),
        },
        DS::File => Subject::File {
            entity: reforge_schema::EntityRef::new(anchor, detection.path.clone(), None),
        },
        DS::Symbol { name, .. } => Subject::Symbol {
            entity: reforge_schema::EntityRef::new(
                anchor,
                detection.path.clone(),
                Some(name.clone()).filter(|v| !v.trim().is_empty()),
            ),
        },
        DS::Group => {
            let mut members: Vec<_> = detection
                .related_locations
                .iter()
                .map(|loc| {
                    let canonical = reforge_schema::canonical_path(&loc.path);
                    let cleaned = loc.name.clone().filter(|n| !n.trim().is_empty());
                    let key = loc.entity_key.clone().unwrap_or_else(|| {
                        format!(
                            "{}:{}:{}",
                            language_for_path(&canonical).unwrap_or("unknown"),
                            canonical,
                            cleaned.as_deref().unwrap_or("member")
                        )
                    });
                    reforge_schema::EntityRef::new(key, canonical, cleaned)
                })
                .collect();
            if members.is_empty() {
                members.push(reforge_schema::EntityRef::new(
                    anchor,
                    detection.path.clone(),
                    None,
                ));
            }
            Subject::Group { members }
        }
    }
}

fn is_repository_root(path: &str) -> bool {
    !path.is_empty()
        && std::path::Path::new(path)
            .components()
            .all(|c| matches!(c, std::path::Component::CurDir))
}

fn convert_evidence(detection: &DetectedEvidence, anchor: &str) -> Evidence {
    let mut evidence = Evidence::new(detection.kind.rule_id(), anchor, &detection.message);
    evidence.measurements = detection
        .metrics
        .iter()
        .map(|m| Measurement {
            name: m.name.to_string(),
            value: m.value as f64,
            threshold: m.threshold.map(|v| v as f64),
            comparison: m
                .threshold
                .map(|_| m.name.threshold_comparison(detection.kind)),
            unit: m.unit.clone(),
        })
        .collect();
    let primary_symbol = match &detection.subject {
        crate::model::DetectedSubject::Symbol { name, .. } if !name.trim().is_empty() => {
            Some(name.clone())
        }
        _ => None,
    };
    let mut primary = Location {
        path: reforge_schema::canonical_path(&detection.path),
        line: detection.line.filter(|&line| line > 0),
        symbol: primary_symbol,
    };
    let mut related = Vec::with_capacity(detection.related_locations.len());
    for location in &detection.related_locations {
        let loc = Location {
            path: reforge_schema::canonical_path(&location.path),
            line: (location.line > 0).then_some(location.line),
            symbol: location.name.clone().filter(|n| !n.trim().is_empty()),
        };
        if loc.path == primary.path && loc.line == primary.line {
            if primary.symbol.is_none() && loc.symbol.is_some() {
                primary.symbol = loc.symbol;
                continue;
            }
            if primary.symbol == loc.symbol || loc.symbol.is_none() {
                continue;
            }
        }
        related.push(loc);
    }
    evidence.locations.push(primary);
    evidence.locations.extend(related);
    evidence
}

fn rule_definition(kind: Rule) -> (&'static str, String, IssueFamily) {
    let meta = crate::manifest::rule_spec(kind);
    (
        kind.rule_id(),
        meta.family.qualified(&meta.analysis),
        meta.family,
    )
}

#[cfg(test)]
mod tests {
    use reforge_schema::ThresholdComparison;

    use super::*;
    use crate::evidence_analysis::DetectedEvidenceInput;
    use crate::model::{DetectedMeasurement, MetricId, RelatedLocation};

    fn rel_loc(path: &str, line: usize, name: &str) -> RelatedLocation {
        RelatedLocation {
            path: path.into(),
            line,
            name: Some(name.into()),
            entity_key: None,
        }
    }

    #[test]
    fn converts_measurements_canonicalizes_and_deduplicates_locations() {
        let det = DetectedEvidence::from(
            DetectedEvidenceInput::group(
                Rule::DuplicateFile,
                r"./src\a.rs",
                Some(1),
                "dup",
                vec![
                    DetectedMeasurement::measurement(MetricId::GroupSize, 2, "files"),
                    DetectedMeasurement::threshold(MetricId::FileLoc, 45, 30, "lines"),
                ],
            )
            .with_related_locations(vec![
                rel_loc(r"./src\a.rs", 1, "entry"),
                rel_loc(r"./src\sub\..\b.rs", 12, "helper"),
                rel_loc(r"src\c.rs", 0, "  "),
            ]),
        );
        let ev = convert_evidence(&det, "dup:a");
        assert_eq!(
            (ev.measurements[0].threshold, ev.measurements[0].comparison),
            (None, None)
        );
        assert_eq!(
            (ev.measurements[1].threshold, ev.measurements[1].comparison),
            (Some(30.0), Some(ThresholdComparison::Gte))
        );
        let locs: Vec<_> = ev
            .locations
            .iter()
            .map(|l| (l.path.as_str(), l.line, l.symbol.as_deref()))
            .collect();
        assert_eq!(
            locs,
            vec![
                ("src/a.rs", Some(1), Some("entry")),
                ("src/b.rs", Some(12), Some("helper")),
                ("src/c.rs", None, None),
            ]
        );
        match candidate_subject(&det, "dup:a").canonicalized() {
            Subject::Group { members } => {
                assert_eq!(members[0].symbol.as_deref(), Some("entry"));
                assert_eq!(members[1].path, "src/b.rs");
                assert!(members[2].key.ends_with(":member"));
            }
            other => panic!("expected group subject, got {other:?}"),
        }
    }
}
