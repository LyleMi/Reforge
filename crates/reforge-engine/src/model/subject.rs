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

            pub fn from_rule_id(id: &str) -> Option<Self> {
                match id {
                    $($full => Some(Self::$variant),)+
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SubjectKind {
    File,
    Symbol,
    Group,
}

impl SubjectKind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Symbol => "symbol",
            Self::Group => "group",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ObservationSource {
    Files,
    Functions,
    Types,
    DependencyNodes,
}

impl ObservationSource {
    pub(crate) const fn source_name(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Functions => "functions",
            Self::Types => "types",
            Self::DependencyNodes => "dependency_nodes",
        }
    }

    pub(crate) const fn metric_name(self) -> &'static str {
        match self {
            Self::Files => "files_scanned",
            Self::Functions => "functions_analyzed",
            Self::Types => "types_analyzed",
            Self::DependencyNodes => "dependency_nodes_analyzed",
        }
    }

    pub(crate) const fn unit(self) -> &'static str {
        match self {
            Self::Files => "file",
            Self::Functions => "function",
            Self::Types => "type",
            Self::DependencyNodes => "dependency_node",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelatedLocation {
    pub path: String,
    pub line: usize,
    pub name: Option<String>,
    pub entity_key: Option<String>,
}

pub const UNIT_FILES: &str = "files";
pub(crate) const PERCENT_SCALE: usize = 100;

#[derive(Debug, Clone, PartialEq)]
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
    fn rule_const_names_and_ids_round_trip_with_serde() {
        for &kind in Rule::ALL {
            let serde_name = serde_json::to_value(kind).unwrap();
            assert_eq!(serde_name.as_str(), Some(kind.as_str()), "{kind:?}");
            assert_eq!(Rule::from_name(kind.as_str()), Some(kind), "{kind:?}");
            assert_eq!(Rule::from_rule_id(kind.rule_id()), Some(kind), "{kind:?}");
        }
        assert_eq!(Rule::from_name("not_a_real_rule"), None);
        assert_eq!(Rule::from_rule_id("reforge.codebase.not_a_real_rule"), None);
    }
}
