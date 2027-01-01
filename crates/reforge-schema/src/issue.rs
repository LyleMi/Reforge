use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::fingerprint::normalize_zero;
use crate::path::canonical_path_cow;
use crate::{canonical_path, content_fingerprint, evidence_id, issue_id};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityRef {
    pub key: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
}

impl EntityRef {
    pub fn new(key: impl Into<String>, path: impl Into<String>, symbol: Option<String>) -> Self {
        let mut entity = Self {
            key: key.into(),
            path: path.into(),
            symbol,
        };
        entity.canonicalize();
        entity
    }

    fn canonicalize(&mut self) {
        canonicalize_path_and_symbol(&mut self.path, &mut self.symbol);
    }

    pub(crate) fn identity(&self) -> String {
        let mut out = String::new();
        encode_identity_part(&mut out, &self.key);
        encode_identity_part(&mut out, &canonical_path_cow(&self.path));
        encode_identity_part(
            &mut out,
            self.symbol
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_default(),
        );
        out
    }
}

fn canonicalize_path_and_symbol(path: &mut String, symbol: &mut Option<String>) {
    *path = canonical_path(path);
    if symbol
        .as_deref()
        .is_some_and(|value| value.trim().is_empty())
    {
        *symbol = None;
    }
}

fn encode_identity_part(out: &mut String, part: &str) {
    use std::fmt::Write as _;

    let _ = write!(out, "{}:{part};", part.len());
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Subject {
    Repository,
    Directory { entity: EntityRef },
    File { entity: EntityRef },
    Symbol { entity: EntityRef },
    Group { members: Vec<EntityRef> },
}

impl Subject {
    pub fn canonicalized(mut self) -> Self {
        match &mut self {
            Self::Repository => {}
            Self::Directory { entity } | Self::File { entity } | Self::Symbol { entity } => {
                entity.canonicalize();
            }
            Self::Group { members } => {
                for member in &mut *members {
                    member.canonicalize();
                }
                members.sort();
                members.dedup();
            }
        }
        self
    }

    pub fn identity(&self) -> String {
        match self {
            Self::Repository => "repository".into(),
            Self::Directory { entity } => format!("directory:{}", entity.identity()),
            Self::File { entity } => format!("file:{}", entity.identity()),
            Self::Symbol { entity } => format!("symbol:{}", entity.identity()),
            Self::Group { members } => {
                let ordered = members
                    .iter()
                    .map(EntityRef::identity)
                    .collect::<BTreeSet<_>>();
                let mut out = String::from("group:");
                for member in ordered {
                    encode_identity_part(&mut out, &member);
                }
                out
            }
        }
    }

    pub fn entities(&self) -> &[EntityRef] {
        match self {
            Self::Repository => &[],
            Self::Directory { entity } | Self::File { entity } | Self::Symbol { entity } => {
                std::slice::from_ref(entity)
            }
            Self::Group { members } => members,
        }
    }

    pub fn display_name(&self) -> String {
        match self {
            Self::Repository => "repository".into(),
            Self::Directory { entity } | Self::File { entity } => {
                canonical_path_cow(&entity.path).into_owned()
            }
            Self::Symbol { entity } => format!(
                "{} in {}",
                entity.symbol.as_deref().unwrap_or(&entity.key),
                canonical_path_cow(&entity.path)
            ),
            Self::Group { members } => {
                let count = members.len();
                format!("{count} related items")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
}

impl Location {
    fn canonicalize(&mut self) {
        canonicalize_path_and_symbol(&mut self.path, &mut self.symbol);
    }

    pub fn display(&self) -> String {
        let base = match self.line {
            Some(line) => format!("{}:{line}", self.path),
            None => self.path.clone(),
        };
        match &self.symbol {
            Some(symbol) if !symbol.is_empty() => format!("{base} ({symbol})"),
            _ => base,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThresholdComparison {
    Gt,
    Gte,
    Lt,
}

impl ThresholdComparison {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gt => "gt",
            Self::Gte => "gte",
            Self::Lt => "lt",
        }
    }
}

impl std::fmt::Display for ThresholdComparison {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measurement {
    pub name: String,
    pub value: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<ThresholdComparison>,
    pub unit: String,
}

impl Measurement {
    pub fn cmp_canonical(&self, other: &Self) -> std::cmp::Ordering {
        self.name
            .cmp(&other.name)
            .then_with(|| self.unit.cmp(&other.unit))
            .then_with(|| normalize_zero(self.value).total_cmp(&normalize_zero(other.value)))
            .then_with(|| match (self.threshold, other.threshold) {
                (None, None) => std::cmp::Ordering::Equal,
                (None, Some(_)) => std::cmp::Ordering::Less,
                (Some(_), None) => std::cmp::Ordering::Greater,
                (Some(a), Some(b)) => normalize_zero(a).total_cmp(&normalize_zero(b)),
            })
            .then_with(|| self.comparison.cmp(&other.comparison))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub id: String,
    pub rule: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measurements: Vec<Measurement>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<Location>,
}

impl Evidence {
    pub fn new(rule: impl Into<String>, semantic_anchor: &str, message: impl Into<String>) -> Self {
        let rule = rule.into();
        Self {
            id: evidence_id(&rule, semantic_anchor),
            rule,
            message: message.into(),
            measurements: Vec::new(),
            locations: Vec::new(),
        }
    }

    pub fn is_canonically_equivalent(&self, other: &Self) -> bool {
        crate::fingerprint::evidence_digest(self) == crate::fingerprint::evidence_digest(other)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Issue {
    pub id: String,
    pub kind: IssueKind,
    pub content_fingerprint: String,
    pub analysis: String,
    pub family: String,
    pub subject: Subject,
    pub title: String,
    pub guidance: String,
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueKind {
    Advisory,
    Policy,
}

impl IssueKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Advisory => "advisory",
            Self::Policy => "policy",
        }
    }
}

impl std::fmt::Display for IssueKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IssueInput {
    pub kind: IssueKind,
    pub analysis: String,
    pub family: String,
    pub subject: Subject,
    pub title: String,
    pub guidance: String,
    pub evidence: Vec<Evidence>,
}

impl Issue {
    pub fn new(input: IssueInput) -> Self {
        let IssueInput {
            kind,
            analysis,
            family,
            subject,
            title,
            guidance,
            mut evidence,
        } = input;
        let subject = subject.canonicalized();
        for item in &mut evidence {
            for location in &mut item.locations {
                location.canonicalize();
            }
        }
        evidence.sort_by(|left, right| left.id.cmp(&right.id));
        let mut issue = Self {
            id: issue_id(&family, &subject),
            kind,
            content_fingerprint: String::new(),
            analysis,
            family,
            subject,
            title,
            guidance,
            evidence,
        };
        issue.content_fingerprint = content_fingerprint(&issue);
        issue
    }
}
