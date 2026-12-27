use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MetricId {
    #[serde(rename = "file.loc")]
    FileLoc,
    #[serde(rename = "file.imports")]
    FileImports,
    #[serde(rename = "file.public_items")]
    FilePublicItems,
    #[serde(rename = "directory.source_files")]
    DirectorySourceFiles,
    #[serde(rename = "function.loc")]
    FunctionLoc,
    #[serde(rename = "function.complexity")]
    FunctionComplexity,
    #[serde(rename = "function.nesting_depth")]
    FunctionNestingDepth,
    #[serde(rename = "function.parameter_count")]
    FunctionParameterCount,
    #[serde(rename = "type.loc")]
    TypeLoc,
    #[serde(rename = "type.member_count")]
    TypeMemberCount,
    #[serde(rename = "group.size")]
    GroupSize,
    #[serde(rename = "file.function_count")]
    FileFunctionCount,
    #[serde(rename = "file.functions_per_100_lines")]
    FileFunctionsPerHundredLines,
    #[serde(rename = "file.small_function_ratio")]
    FileSmallFunctionRatio,
    #[serde(rename = "file.module_function_count")]
    FileModuleFunctionCount,
    #[serde(rename = "file.responsibility_cluster_count")]
    FileResponsibilityClusterCount,
    #[serde(rename = "file.clustered_function_percent")]
    FileClusteredFunctionPercent,
    #[serde(rename = "dependency.cycle_files")]
    DependencyCycleFiles,
    #[serde(rename = "dependency.cycle_edges")]
    DependencyCycleEdges,
    #[serde(rename = "dependency.cycle_density_percent")]
    DependencyCycleDensityPercent,
    #[serde(rename = "dependency.depth")]
    DependencyDepth,
    #[serde(rename = "dependency.instability_percent")]
    DependencyInstabilityPercent,
    #[serde(rename = "dependency.fan_out")]
    DependencyFanOut,
    #[serde(rename = "dependency.fan_in")]
    DependencyFanIn,
    #[serde(rename = "dependency.transitive_fan_out")]
    DependencyTransitiveFanOut,
    #[serde(rename = "dependency.transitive_fan_in")]
    DependencyTransitiveFanIn,
    #[serde(rename = "function.references")]
    FunctionReferences,
    #[serde(rename = "flow.module_hops")]
    FlowModuleHops,
    #[serde(rename = "flow.call_edges")]
    FlowCallEdges,
    #[serde(rename = "flow.path_steps")]
    FlowPathSteps,
    #[serde(rename = "flow.unresolved_edges")]
    FlowUnresolvedEdges,
    #[serde(rename = "flow.policy_conforming_paths")]
    FlowPolicyConformingPaths,
    #[serde(rename = "flow.policy_bypass_paths")]
    FlowPolicyBypassPaths,
    #[serde(rename = "flow.function_hops")]
    FlowFunctionHops,
    #[serde(rename = "flow.relay_ratio_percent")]
    FlowRelayRatioPercent,
    #[serde(rename = "flow.sink_count")]
    FlowSinkCount,
    #[serde(rename = "flow.branch_count")]
    FlowBranchCount,
    #[serde(rename = "flow.module_count")]
    FlowModuleCount,
    #[serde(rename = "flow.max_path_steps")]
    FlowMaxPathSteps,
}

impl MetricId {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FileLoc => "file.loc",
            Self::FileImports => "file.imports",
            Self::FilePublicItems => "file.public_items",
            Self::DirectorySourceFiles => "directory.source_files",
            Self::FunctionLoc => "function.loc",
            Self::FunctionComplexity => "function.complexity",
            Self::FunctionNestingDepth => "function.nesting_depth",
            Self::FunctionParameterCount => "function.parameter_count",
            Self::TypeLoc => "type.loc",
            Self::TypeMemberCount => "type.member_count",
            Self::GroupSize => "group.size",
            Self::FileFunctionCount => "file.function_count",
            Self::FileFunctionsPerHundredLines => "file.functions_per_100_lines",
            Self::FileSmallFunctionRatio => "file.small_function_ratio",
            Self::FileModuleFunctionCount => "file.module_function_count",
            Self::FileResponsibilityClusterCount => "file.responsibility_cluster_count",
            Self::FileClusteredFunctionPercent => "file.clustered_function_percent",
            Self::DependencyCycleFiles => "dependency.cycle_files",
            Self::DependencyCycleEdges => "dependency.cycle_edges",
            Self::DependencyCycleDensityPercent => "dependency.cycle_density_percent",
            Self::DependencyDepth => "dependency.depth",
            Self::DependencyInstabilityPercent => "dependency.instability_percent",
            Self::DependencyFanOut => "dependency.fan_out",
            Self::DependencyFanIn => "dependency.fan_in",
            Self::DependencyTransitiveFanOut => "dependency.transitive_fan_out",
            Self::DependencyTransitiveFanIn => "dependency.transitive_fan_in",
            Self::FunctionReferences => "function.references",
            Self::FlowModuleHops => "flow.module_hops",
            Self::FlowCallEdges => "flow.call_edges",
            Self::FlowPathSteps => "flow.path_steps",
            Self::FlowUnresolvedEdges => "flow.unresolved_edges",
            Self::FlowPolicyConformingPaths => "flow.policy_conforming_paths",
            Self::FlowPolicyBypassPaths => "flow.policy_bypass_paths",
            Self::FlowFunctionHops => "flow.function_hops",
            Self::FlowRelayRatioPercent => "flow.relay_ratio_percent",
            Self::FlowSinkCount => "flow.sink_count",
            Self::FlowBranchCount => "flow.branch_count",
            Self::FlowModuleCount => "flow.module_count",
            Self::FlowMaxPathSteps => "flow.max_path_steps",
        }
    }
}

impl std::fmt::Display for MetricId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_id_as_str_matches_serde_renames() {
        let all = [
            MetricId::FileLoc,
            MetricId::FileImports,
            MetricId::FilePublicItems,
            MetricId::DirectorySourceFiles,
            MetricId::FunctionLoc,
            MetricId::FunctionComplexity,
            MetricId::FunctionNestingDepth,
            MetricId::FunctionParameterCount,
            MetricId::TypeLoc,
            MetricId::TypeMemberCount,
            MetricId::GroupSize,
            MetricId::FileFunctionCount,
            MetricId::FileFunctionsPerHundredLines,
            MetricId::FileSmallFunctionRatio,
            MetricId::FileModuleFunctionCount,
            MetricId::FileResponsibilityClusterCount,
            MetricId::FileClusteredFunctionPercent,
            MetricId::DependencyCycleFiles,
            MetricId::DependencyCycleEdges,
            MetricId::DependencyCycleDensityPercent,
            MetricId::DependencyDepth,
            MetricId::DependencyInstabilityPercent,
            MetricId::DependencyFanOut,
            MetricId::DependencyFanIn,
            MetricId::DependencyTransitiveFanOut,
            MetricId::DependencyTransitiveFanIn,
            MetricId::FunctionReferences,
            MetricId::FlowModuleHops,
            MetricId::FlowCallEdges,
            MetricId::FlowPathSteps,
            MetricId::FlowUnresolvedEdges,
            MetricId::FlowPolicyConformingPaths,
            MetricId::FlowPolicyBypassPaths,
            MetricId::FlowFunctionHops,
            MetricId::FlowRelayRatioPercent,
            MetricId::FlowSinkCount,
            MetricId::FlowBranchCount,
            MetricId::FlowModuleCount,
            MetricId::FlowMaxPathSteps,
        ];
        for metric in all {
            let serialized = serde_json::to_value(metric).unwrap();
            assert_eq!(serialized.as_str(), Some(metric.as_str()));
        }
    }
}
