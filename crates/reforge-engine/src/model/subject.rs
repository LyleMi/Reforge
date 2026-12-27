use super::*;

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
    LargeDirectory => ("large_directory", "reforge.codebase.large_directory"),
    DebtMarker => ("debt_marker", "reforge.codebase.debt_marker"),
    CommentHygiene => ("comment_hygiene", "reforge.codebase.comment_hygiene"),
    SimilarFunctions => ("similar_functions", "reforge.codebase.similar_functions"),
    LongFunction => ("long_function", "reforge.codebase.long_function"),
    ComplexFunction => ("complex_function", "reforge.codebase.complex_function"),
    DeepNesting => ("deep_nesting", "reforge.codebase.deep_nesting"),
    ManyParameters => ("many_parameters", "reforge.codebase.many_parameters"),
    LargeType => ("large_type", "reforge.codebase.large_type"),
    LargePublicSurface => ("large_public_surface", "reforge.codebase.large_public_surface"),
    ImportHeavyFile => ("import_heavy_file", "reforge.codebase.import_heavy_file"),
    FunctionProliferation => ("function_proliferation", "reforge.codebase.function_proliferation"),
    LowModuleCohesion => ("low_module_cohesion", "reforge.codebase.low_module_cohesion"),
    RedefinedName => ("redefined_name", "reforge.codebase.redefined_name"),
    DuplicateFile => ("duplicate_file", "reforge.codebase.duplicate_file"),
    UnusedFunction => ("unused_function", "reforge.codebase.unused_function"),
    RepeatedLiteral => ("repeated_literal", "reforge.codebase.repeated_literal"),
    RepeatedErrorPattern => ("repeated_error_pattern", "reforge.codebase.repeated_error_pattern"),
    TestDuplication => ("test_duplication", "reforge.codebase.test_duplication"),
    HappyPathOnlyTests => ("happy_path_only_tests", "reforge.codebase.happy_path_only_tests"),
    FileNamingDrift => ("file_naming_drift", "reforge.codebase.file_naming_drift"),
    DirectoryDrift => ("directory_drift", "reforge.codebase.directory_drift"),
    DataClump => ("data_clump", "reforge.codebase.data_clump"),
    ParallelImplementation => ("parallel_implementation", "reforge.codebase.parallel_implementation"),
    ShadowedAbstraction => ("shadowed_abstraction", "reforge.codebase.shadowed_abstraction"),
    DuplicateTypeShape => ("duplicate_type_shape", "reforge.codebase.duplicate_type_shape"),
    ConfigKeyDrift => ("config_key_drift", "reforge.codebase.config_key_drift"),
    FixtureFactoryDrift => ("fixture_factory_drift", "reforge.codebase.fixture_factory_drift"),
    GenericBucketDrift => ("generic_bucket_drift", "reforge.codebase.generic_bucket_drift"),
    AdapterBoundaryBypass => ("adapter_boundary_bypass", "reforge.codebase.adapter_boundary_bypass"),
    AdapterFlowBypass => ("adapter_flow_bypass", "reforge.dataflow.adapter_flow_bypass"),
    ExcessiveRelay => ("excessive_relay", "reforge.dataflow.excessive_relay"),
    FlowFanOut => ("flow_fan_out", "reforge.dataflow.flow_fan_out"),
    StaleCompatibilityPath => ("stale_compatibility_path", "reforge.codebase.stale_compatibility_path"),
    DependencyCycle => ("dependency_cycle", "reforge.codebase.dependency_cycle"),
    DependencyHub => ("dependency_hub", "reforge.codebase.dependency_hub"),
    VocabularyDrift => ("vocabulary_drift", "reforge.codebase.vocabulary_drift"),
    SplitResourceOwnership => ("split_resource_ownership", "reforge.codebase.split_resource_ownership"),
    IgnoredBoundaryInput => ("ignored_boundary_input", "reforge.codebase.ignored_boundary_input"),
    DeviantEntryGuard => ("deviant_entry_guard", "reforge.codebase.deviant_entry_guard"),
    AntiGaming => ("anti_gaming", "reforge.codebase.anti_gaming"),
    ArchitectureContract => ("architecture_contract", "reforge.codebase.architecture_contract"),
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
    DataflowSources,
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
            Self::DataflowSources => "dataflow_sources",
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
            Self::DataflowSources => "dataflow_sources_evaluated",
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
            Self::DataflowSources => "dataflow_source",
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
            let spec = crate::detectors::manifest::rule_registry()
                .iter()
                .find(|entry| entry.kind == kind)
                .unwrap();
            assert_eq!(kind.rule_id(), spec.rule, "{kind:?}");
        }
        assert_eq!(Rule::from_name("not_a_real_rule"), None);
    }
}
