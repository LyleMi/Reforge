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
        let subject_kind = match &input.subject {
            DetectedSubject::Repository => crate::model::SubjectKind::Repository,
            DetectedSubject::Directory => crate::model::SubjectKind::Directory,
            DetectedSubject::File => crate::model::SubjectKind::File,
            DetectedSubject::Symbol { .. } => crate::model::SubjectKind::Symbol,
            DetectedSubject::Group => crate::model::SubjectKind::Group,
        };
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
