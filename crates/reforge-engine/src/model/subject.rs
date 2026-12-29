use serde::{Deserialize, Serialize};

use super::MetricId;

macro_rules! define_rules {
    ($($variant:ident => ($name:literal, $full:literal)),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum Rule {
            $($variant),+
        }

        impl Rule {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $name),+
                }
            }

            pub const fn rule_id(self) -> &'static str {
                match self {
                    $(Self::$variant => $full),+
                }
            }

            pub fn from_name(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

define_rules!(
    LargeFile => ("large_file", "reforge.codebase.large_file"),
    LongFunction => ("long_function", "reforge.codebase.long_function"),
    ComplexFunction => ("complex_function", "reforge.codebase.complex_function"),
    DeepNesting => ("deep_nesting", "reforge.codebase.deep_nesting"),
    LargeType => ("large_type", "reforge.codebase.large_type"),
    RedefinedName => ("redefined_name", "reforge.codebase.redefined_name"),
    DuplicateFile => ("duplicate_file", "reforge.codebase.duplicate_file"),
    DependencyCycle => ("dependency_cycle", "reforge.codebase.dependency_cycle"),
    AntiGaming => ("anti_gaming", "reforge.codebase.anti_gaming"),
    ArchitectureContract => ("architecture_contract", "reforge.codebase.architecture_contract"),
    ArtificialFragmentation => ("artificial_fragmentation", "reforge.codebase.artificial_fragmentation"),
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Repository,
    Directory,
    File,
    Symbol,
    Group,
}

impl SubjectKind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Repository => "repository",
            Self::Directory => "directory",
            Self::File => "file",
            Self::Symbol => "symbol",
            Self::Group => "group",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservationSource {
    Repositories,
    Directories,
    Files,
    Functions,
    Types,
    FunctionPairs,
    DependencyNodes,
}

impl ObservationSource {
    pub(crate) const fn source_name(self) -> &'static str {
        match self {
            Self::Repositories => "repositories",
            Self::Directories => "directories",
            Self::Files => "files",
            Self::Functions => "functions",
            Self::Types => "types",
            Self::FunctionPairs => "function_pairs",
            Self::DependencyNodes => "dependency_nodes",
        }
    }

    pub(crate) const fn metric_name(self) -> &'static str {
        match self {
            Self::Repositories => "repositories_scanned",
            Self::Directories => "directories_scanned",
            Self::Files => "files_scanned",
            Self::Functions => "functions_analyzed",
            Self::Types => "types_analyzed",
            Self::FunctionPairs => "function_pairs_compared",
            Self::DependencyNodes => "dependency_nodes_analyzed",
        }
    }

    pub(crate) const fn unit(self) -> &'static str {
        match self {
            Self::Repositories => "repository",
            Self::Directories => "directory",
            Self::Files => "file",
            Self::Functions => "function",
            Self::Types => "type",
            Self::FunctionPairs => "function_pair",
            Self::DependencyNodes => "dependency_node",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedLocation {
    pub path: String,
    pub line: usize,
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_key: Option<String>,
}

pub const UNIT_FILES: &str = "files";
pub(crate) const PERCENT_SCALE: usize = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectedMeasurement {
    pub name: MetricId,
    pub value: usize,
    pub threshold: Option<usize>,
    pub unit: String,
}

impl DetectedMeasurement {
    pub fn threshold(
        name: MetricId,
        value: usize,
        threshold: usize,
        unit: impl Into<String>,
    ) -> Self {
        Self {
            name,
            value,
            threshold: Some(threshold),
            unit: unit.into(),
        }
    }

    pub fn measurement(name: MetricId, value: usize, unit: impl Into<String>) -> Self {
        Self {
            name,
            value,
            threshold: None,
            unit: unit.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_const_names_and_ids_match_serde_and_manifest() {
        for &kind in Rule::ALL {
            let serde_name = serde_json::to_value(kind).unwrap();
            assert_eq!(serde_name.as_str(), Some(kind.as_str()), "{kind:?}");
            assert_eq!(Rule::from_name(kind.as_str()), Some(kind), "{kind:?}");
            let spec = crate::manifest::rule_registry()
                .iter()
                .find(|entry| entry.kind == kind)
                .unwrap();
            assert_eq!(kind.rule_id(), spec.rule, "{kind:?}");
        }
        assert_eq!(Rule::from_name("not_a_real_rule"), None);
    }
}
