//! Shared syntax-aware comment extraction and classification helpers.
//!
//! Lives under `lang` so `scan` and `api::comments` both depend downward on
//! language-level comment primitives without upward `scan` -> `api` edges.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod classify;
mod extract;
mod languages;

pub(crate) use extract::{
    body, collect_comment_nodes, comments, comments_from_tree, parse, supported, syntax_signature,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentKind {
    Line,
    Block,
    Documentation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    pub path: String,
    pub source_hash: String,
    /// Byte offsets in decoded UTF-8, excluding the original BOM.
    pub start_byte: usize,
    pub end_byte: usize,
    pub line: usize,
    pub end_line: usize,
    pub kind: CommentKind,
    pub text: String,
    pub symbol: Option<String>,
    pub context_start_line: usize,
    pub context: String,
    pub protected: bool,
    pub reasons: Vec<String>,
    /// Review hints, never authorization to delete.
    pub suggestions: Vec<String>,
}

pub(crate) fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
