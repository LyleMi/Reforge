use super::*;

macro_rules! define_rules {
    ($($variant:ident),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum Rule {
            $($variant),+
        }

        impl Rule {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
        }
    };
}

define_rules!(
    LargeFile,
    LargeDirectory,
    DebtMarker,
    CommentHygiene,
    SimilarFunctions,
    LongFunction,
    ComplexFunction,
    DeepNesting,
    ManyParameters,
    LargeType,
    LargePublicSurface,
    ImportHeavyFile,
    FunctionProliferation,
    LowModuleCohesion,
    RedefinedName,
    DuplicateFile,
    UnusedFunction,
    RepeatedLiteral,
    RepeatedErrorPattern,
    TestDuplication,
    HappyPathOnlyTests,
    FileNamingDrift,
    DirectoryDrift,
    DataClump,
    ParallelImplementation,
    ShadowedAbstraction,
    DuplicateTypeShape,
    ConfigKeyDrift,
    FixtureFactoryDrift,
    GenericBucketDrift,
    AdapterBoundaryBypass,
    AdapterFlowBypass,
    ExcessiveRelay,
    FlowFanOut,
    StaleCompatibilityPath,
    DependencyCycle,
    DependencyHub,
    VocabularyDrift,
    SplitResourceOwnership,
    IgnoredBoundaryInput,
    DeviantEntryGuard,
    AntiGaming,
    ArchitectureContract,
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
