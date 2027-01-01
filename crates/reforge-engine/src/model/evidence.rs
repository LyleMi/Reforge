use serde::{Deserialize, Serialize};

use super::{DetectedMeasurement, RelatedLocation, Rule};

/// Detector output before it is projected into the public report schema.
///
/// Identity belongs to the schema projection. Internally we retain only the
/// semantic anchor needed to derive that identity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DetectedSubject {
    Repository,
    Directory,
    File,
    Symbol {
        declaration_kind: String,
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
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
}
