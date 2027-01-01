use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseFailureReason {
    SyntaxError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceFailureReason {
    IoError,
    UnsupportedEncoding,
    InvalidEncoding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFailure {
    pub path: String,
    pub reason: SourceFailureReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseFailure {
    pub path: String,
    pub language: String,
    pub reason: ParseFailureReason,
}

pub(crate) fn parse_failure_limitation(count: usize) -> reforge_schema::CoverageLimitation {
    reforge_schema::CoverageLimitation {
        code: reforge_schema::LIMITATION_PARSE_FAILURE.into(),
        count,
        message: "source files could not be parsed".into(),
    }
}

pub(crate) fn source_read_failure_limitation(count: usize) -> reforge_schema::CoverageLimitation {
    reforge_schema::CoverageLimitation {
        code: reforge_schema::LIMITATION_SOURCE_READ_FAILURE.into(),
        count,
        message: "source files could not be read".into(),
    }
}
