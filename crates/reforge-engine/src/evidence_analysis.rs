use std::collections::BTreeMap;

use crate::manifest::input_metrics;
use crate::model::{DetectedEvidence, DetectedMeasurement, DetectedSubject, RelatedLocation, Rule};

#[derive(Debug, Clone)]
pub struct DetectedEvidenceInput {
    kind: Rule,
    subject: DetectedSubject,
    language: String,
    path: String,
    line: Option<usize>,
    message: String,
    metrics: Vec<DetectedMeasurement>,
    related_locations: Vec<RelatedLocation>,
}

impl DetectedEvidenceInput {
    pub fn with_subject(
        kind: Rule,
        subject: DetectedSubject,
        path: impl Into<String>,
        line: Option<usize>,
        message: impl Into<String>,
        metrics: Vec<DetectedMeasurement>,
    ) -> Self {
        let declared_metrics = input_metrics(kind);
        assert!(
            metrics
                .iter()
                .all(|metric| declared_metrics.contains(&metric.name)),
            "detection {kind:?} emitted a metric outside its detector contract"
        );
        let path = path.into();
        let language = language_for_path(&path).to_owned();
        Self {
            kind,
            subject,
            language,
            path,
            line,
            message: message.into(),
            metrics,
            related_locations: Vec::new(),
        }
    }

    pub fn file(
        kind: Rule,
        path: impl Into<String>,
        line: Option<usize>,
        message: impl Into<String>,
        metrics: Vec<DetectedMeasurement>,
    ) -> Self {
        Self::with_subject(kind, DetectedSubject::File, path, line, message, metrics)
    }

    pub fn group(
        kind: Rule,
        path: impl Into<String>,
        line: Option<usize>,
        message: impl Into<String>,
        metrics: Vec<DetectedMeasurement>,
    ) -> Self {
        Self::with_subject(kind, DetectedSubject::Group, path, line, message, metrics)
    }

    pub fn with_related_locations(mut self, related_locations: Vec<RelatedLocation>) -> Self {
        self.related_locations = related_locations;
        self
    }
}

fn language_for_path(path: &str) -> &'static str {
    crate::lang::language_name_for_path(std::path::Path::new(path)).unwrap_or("unknown")
}

impl From<DetectedEvidenceInput> for DetectedEvidence {
    fn from(input: DetectedEvidenceInput) -> Self {
        let subject_kind = input.subject.kind();
        let contract = crate::manifest::rule_spec(input.kind);
        assert!(
            contract.allowed_subjects.contains(&subject_kind),
            "detection {:?} emitted a subject outside its detector contract",
            input.kind
        );
        DetectedEvidence {
            semantic_anchor: format!("path:{}", crate::pathing::normalize_path_text(&input.path)),
            kind: input.kind,
            subject: input.subject,
            language: input.language,
            path: input.path,
            line: input.line,
            metrics: input.metrics,
            message: input.message,
            related_locations: input.related_locations,
        }
    }
}

pub(crate) fn sort_detections(detections: &mut [DetectedEvidence]) {
    detections.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then(left.path.cmp(&right.path))
            .then(left.line.cmp(&right.line))
            .then(left.message.cmp(&right.message))
    });
}

pub(crate) fn related_location(
    path: &str,
    line: usize,
    name: Option<String>,
    entity_key: Option<String>,
) -> RelatedLocation {
    RelatedLocation {
        path: path.to_string(),
        line,
        name,
        entity_key,
    }
}

pub(crate) fn file_related_location(path: &str, name: Option<&str>) -> RelatedLocation {
    related_location(
        path,
        1,
        name.map(str::to_string),
        Some(format!(
            "file:{}",
            crate::pathing::normalize_control_path(path)
        )),
    )
}

pub(crate) fn next_ordinal<K: Ord>(ordinals: &mut BTreeMap<K, usize>, key: K) -> usize {
    let ord = ordinals.entry(key).or_insert(0);
    *ord += 1;
    *ord
}

pub(crate) fn format_ordinal_suffix(base: &str, ordinal: usize) -> String {
    if ordinal == 1 {
        base.to_string()
    } else {
        format!("{base}#{ordinal}")
    }
}

pub(crate) fn format_ordinal_key(prefix: &str, item: &str, ordinal: usize) -> String {
    format_ordinal_suffix(&format!("{prefix}:{item}"), ordinal)
}

#[cfg(test)]
mod contract_tests {
    use super::*;
    use crate::model::MetricId;

    #[test]
    #[should_panic(expected = "outside its detector contract")]
    fn rejects_metrics_not_declared_by_detector() {
        let _ = DetectedEvidence::from(DetectedEvidenceInput::file(
            Rule::LargeFile,
            "src/lib.rs",
            Some(1),
            "",
            vec![DetectedMeasurement::threshold(
                MetricId::GroupSize,
                3,
                2,
                "items",
            )],
        ));
    }

    #[test]
    #[should_panic(expected = "outside its detector contract")]
    fn rejects_function_loc_on_rules_with_empty_declared_metrics() {
        let _ = DetectedEvidence::from(DetectedEvidenceInput::with_subject(
            Rule::ArchitectureContract,
            DetectedSubject::symbol("contract", "get-readonly", Some("L12".into())),
            "src/routes.py",
            Some(12),
            "contract violation",
            vec![DetectedMeasurement::measurement(
                MetricId::FunctionLoc,
                15,
                "lines",
            )],
        ));
    }
}
