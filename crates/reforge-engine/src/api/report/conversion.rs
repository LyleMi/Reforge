use std::collections::BTreeMap;

use reforge_schema::{Evidence, Issue, Location, Measurement, Subject};

use crate::api::config::{Config, owner_selected};
use crate::model::{DetectedEvidence, IssueFamily, Rule, RunResult};

use super::coverage::language_for_path;

pub(super) fn selected_detections<'a>(
    run: &'a RunResult,
    config: &Config,
) -> Vec<&'a DetectedEvidence> {
    let mut selected = run
        .detected_evidence
        .iter()
        .filter(|detection| {
            if !owner_selected(&config.enabled, detection.kind) {
                return false;
            }
            let rule = crate::manifest::rule_spec(detection.kind);
            config.rule_enabled(&rule.rule, rule.default_enabled)
        })
        .collect::<Vec<_>>();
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
    detections.sort_by(|left, right| {
        left.kind
            .rule_id()
            .cmp(right.kind.rule_id())
            .then(left.semantic_anchor.cmp(&right.semantic_anchor))
            .then(left.path.cmp(&right.path))
            .then(left.line.cmp(&right.line))
            .then(left.message.cmp(&right.message))
    });
}

fn next_unique_anchor<'a>(
    rule: &'static str,
    base_anchor: &'a str,
    seen: &mut BTreeMap<(&'static str, &'a str), usize>,
) -> String {
    let count = seen.entry((rule, base_anchor)).or_insert(0);
    *count += 1;
    if *count == 1 {
        base_anchor.to_string()
    } else {
        format!("{base_anchor}~{count}")
    }
}

fn candidate_subject(detection: &DetectedEvidence, anchor: &str) -> Subject {
    match &detection.subject {
        crate::model::DetectedSubject::Repository => Subject::Repository,
        crate::model::DetectedSubject::Directory if is_repository_root(&detection.path) => {
            Subject::Repository
        }
        crate::model::DetectedSubject::Directory => Subject::Directory {
            entity: reforge_schema::EntityRef::new(anchor, detection.path.clone(), None),
        },
        crate::model::DetectedSubject::File => Subject::File {
            entity: reforge_schema::EntityRef::new(anchor, detection.path.clone(), None),
        },
        crate::model::DetectedSubject::Symbol { name, .. } => Subject::Symbol {
            entity: reforge_schema::EntityRef::new(
                anchor,
                detection.path.clone(),
                Some(name.clone()),
            ),
        },
        crate::model::DetectedSubject::Group => {
            let mut members = detection
                .related_locations
                .iter()
                .map(|location| {
                    reforge_schema::EntityRef::new(
                        location.entity_key.clone().unwrap_or_else(|| {
                            format!(
                                "{}:{}:{}",
                                language_for_path(&location.path).unwrap_or("unknown"),
                                location.path,
                                location.name.as_deref().unwrap_or("member")
                            )
                        }),
                        location.path.clone(),
                        location.name.clone(),
                    )
                })
                .collect::<Vec<_>>();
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
            .all(|component| matches!(component, std::path::Component::CurDir))
}

fn convert_evidence(detection: &DetectedEvidence, anchor: &str) -> Evidence {
    let rule = detection.kind.rule_id();
    let mut evidence = Evidence::new(rule, anchor, &detection.message);
    evidence.measurements = detection
        .metrics
        .iter()
        .map(|metric| Measurement {
            name: metric.name.to_string(),
            value: metric.value as f64,
            threshold: metric.threshold.map(|value| value as f64),
            comparison: metric
                .threshold
                .map(|_| metric.name.threshold_comparison(detection.kind)),
            unit: metric.unit.clone(),
        })
        .collect();
    evidence.locations.push(Location {
        path: detection.path.clone(),
        line: detection.line,
        symbol: None,
    });
    evidence
        .locations
        .extend(detection.related_locations.iter().map(|location| Location {
            path: location.path.clone(),
            line: Some(location.line),
            symbol: location.name.clone(),
        }));
    evidence
}

fn rule_definition(kind: Rule) -> (&'static str, String, IssueFamily) {
    let metadata = crate::manifest::rule_spec(kind);
    (
        kind.rule_id(),
        metadata.family.qualified(&metadata.analysis),
        metadata.family,
    )
}

#[cfg(test)]
mod tests {
    use reforge_schema::ThresholdComparison;

    use super::*;
    use crate::evidence_analysis::DetectedEvidenceInput;
    use crate::model::{DetectedMeasurement, MetricId};

    #[test]
    fn convert_evidence_sets_comparison_only_for_thresholded_measurements() {
        let detection = DetectedEvidence::from(
            DetectedEvidenceInput::new(
                Rule::DuplicateFile,
                "src/a.rs",
                Some(1),
                "duplicate file",
                vec![
                    DetectedMeasurement::measurement(MetricId::GroupSize, 2, "files"),
                    DetectedMeasurement::threshold(MetricId::FileLoc, 45, 30, "lines"),
                ],
            )
            .with_group_subject(),
        );
        let evidence = convert_evidence(&detection, "dup:a");
        assert_eq!(evidence.measurements[0].threshold, None);
        assert_eq!(evidence.measurements[0].comparison, None);
        assert_eq!(evidence.measurements[1].threshold, Some(30.0));
        assert_eq!(
            evidence.measurements[1].comparison,
            Some(ThresholdComparison::Gte)
        );
    }
}
