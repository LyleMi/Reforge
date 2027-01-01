use super::{DetectedMeasurement, RelatedLocation, Rule, SubjectKind};

/// Detector output before it is projected into the public report schema.
///
/// Identity belongs to the schema projection. Internally we retain only the
/// semantic anchor needed to derive that identity.
#[derive(Debug, Clone, PartialEq)]
pub struct DetectedEvidence {
    pub semantic_anchor: String,
    pub kind: Rule,
    pub subject: DetectedSubject,
    pub language: String,
    pub path: String,
    pub line: Option<usize>,
    pub metrics: Vec<DetectedMeasurement>,
    pub message: String,
    pub related_locations: Vec<RelatedLocation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectedSubject {
    File,
    Symbol {
        declaration_kind: String,
        name: String,
        signature: Option<String>,
    },
    Group,
}

impl DetectedSubject {
    pub fn symbol(
        declaration_kind: impl Into<String>,
        name: impl Into<String>,
        signature: Option<String>,
    ) -> Self {
        Self::Symbol {
            declaration_kind: declaration_kind.into(),
            name: name.into(),
            signature,
        }
    }

    pub const fn kind(&self) -> SubjectKind {
        match self {
            Self::File => SubjectKind::File,
            Self::Symbol { .. } => SubjectKind::Symbol,
            Self::Group => SubjectKind::Group,
        }
    }
}
