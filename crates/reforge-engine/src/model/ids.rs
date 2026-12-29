use serde::{Deserialize, Serialize};

use super::Rule;

macro_rules! define_metric_ids {
    ($( $variant:ident => $name:literal ),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum MetricId {
            $(
                #[serde(rename = $name)]
                $variant,
            )+
        }

        impl MetricId {
            #[cfg(test)]
            pub(crate) const ALL: &'static [Self] = &[
                $( Self::$variant, )+
            ];

            pub const fn as_str(self) -> &'static str {
                match self {
                    $( Self::$variant => $name, )+
                }
            }
        }
    };
}

define_metric_ids! {
    FileLoc => "file.loc",
    FunctionLoc => "function.loc",
    FunctionComplexity => "function.complexity",
    FunctionNestingDepth => "function.nesting_depth",
    TypeLoc => "type.loc",
    TypeMemberCount => "type.member_count",
    GroupSize => "group.size",
    DependencyCycleFiles => "dependency.cycle_files",
    DependencyCycleEdges => "dependency.cycle_edges",
    DependencyCycleDensityPercent => "dependency.cycle_density_percent",
    FragmentedClusterCouplingPercent => "fragmentation.cluster_coupling_percent",
}

impl MetricId {
    pub(crate) const fn threshold_comparison(
        self,
        rule: Rule,
    ) -> reforge_schema::ThresholdComparison {
        use reforge_schema::ThresholdComparison;

        if matches!(
            (rule, self),
            (Rule::DuplicateFile, Self::FileLoc)
                | (Rule::ArtificialFragmentation, Self::TypeMemberCount)
        ) {
            return ThresholdComparison::Gte;
        }

        match self {
            Self::GroupSize
            | Self::DependencyCycleFiles
            | Self::DependencyCycleEdges
            | Self::FragmentedClusterCouplingPercent => ThresholdComparison::Gte,
            Self::FileLoc
            | Self::FunctionLoc
            | Self::FunctionComplexity
            | Self::FunctionNestingDepth
            | Self::TypeLoc
            | Self::TypeMemberCount
            | Self::DependencyCycleDensityPercent => ThresholdComparison::Gt,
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
    use reforge_schema::ThresholdComparison;

    use super::*;

    #[test]
    fn metric_id_as_str_matches_serde_renames() {
        for &metric in MetricId::ALL {
            let serialized = serde_json::to_value(metric).unwrap();
            assert_eq!(serialized.as_str(), Some(metric.as_str()));
        }
    }

    #[test]
    fn threshold_comparison_classifies_gt_gte_and_rule_scoped_metrics() {
        assert_eq!(
            MetricId::FileLoc.threshold_comparison(Rule::LargeFile),
            ThresholdComparison::Gt
        );
        assert_eq!(
            MetricId::FunctionLoc.threshold_comparison(Rule::LongFunction),
            ThresholdComparison::Gt
        );
        assert_eq!(
            MetricId::TypeMemberCount.threshold_comparison(Rule::LargeType),
            ThresholdComparison::Gt
        );
        assert_eq!(
            MetricId::GroupSize.threshold_comparison(Rule::DuplicateFile),
            ThresholdComparison::Gte
        );
        assert_eq!(
            MetricId::FragmentedClusterCouplingPercent
                .threshold_comparison(Rule::ArtificialFragmentation),
            ThresholdComparison::Gte
        );
        assert_eq!(
            MetricId::FileLoc.threshold_comparison(Rule::DuplicateFile),
            ThresholdComparison::Gte
        );
        assert_eq!(
            MetricId::TypeMemberCount.threshold_comparison(Rule::ArtificialFragmentation),
            ThresholdComparison::Gte
        );
    }
}
