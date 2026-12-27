use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use reforge_schema::{CoverageLimitation, CoverageObservation, CoverageStatus, RuleExecution};

use crate::detectors::similarity::{ParsedSourceFile, SourceFile};
use crate::model::{
    DependencyGraphNode, FunctionRawMetric, ObservationSource, ParseFailure, Rule, RuleSpec,
    RunStats, SourceFailure, TypeRawMetric,
};

pub(super) struct CoverageProjectionInput<'a> {
    pub(super) manifest: &'a [RuleSpec],
    pub(super) stats: &'a RunStats,
    pub(super) source_files: &'a [SourceFile],
    pub(super) parsed_sources: &'a [ParsedSourceFile],
    pub(super) functions: &'a [FunctionRawMetric],
    pub(super) types: &'a [TypeRawMetric],
    pub(super) dependency_nodes: &'a [DependencyGraphNode],
    pub(super) parse_failures: &'a [ParseFailure],
    pub(super) source_failures: &'a [SourceFailure],
    pub(super) unresolved_dependency_edges: usize,
    pub(super) flow_analysis: &'a crate::model::FlowAnalysisSummary,
    pub(super) similarity_comparisons: &'a crate::detectors::similarity::SimilarityComparisonStats,
    pub(super) architecture_configured: bool,
}

pub(super) fn coverage(input: CoverageProjectionInput<'_>) -> BTreeMap<Rule, RuleExecution> {
    let detected_languages = coverage_languages(input.source_files, input.source_failures);
    let context = CoverageContext {
        input: &input,
        detected_languages: &detected_languages,
    };
    input
        .manifest
        .iter()
        .map(|entry| (entry.kind, rule_execution(entry, &context)))
        .collect()
}

struct CoverageContext<'a, 'input> {
    input: &'a CoverageProjectionInput<'input>,
    detected_languages: &'a BTreeSet<String>,
}

fn coverage_languages(
    source_files: &[SourceFile],
    source_failures: &[SourceFailure],
) -> BTreeSet<String> {
    let mut detected_languages = source_files
        .iter()
        .filter_map(|source| detected_language(&source.path))
        .collect::<BTreeSet<_>>();
    detected_languages.extend(
        source_failures
            .iter()
            .filter_map(|failure| detected_language(Path::new(&failure.path))),
    );
    detected_languages
}

fn rule_execution(entry: &RuleSpec, context: &CoverageContext<'_, '_>) -> RuleExecution {
    let applicable = detector_runtime_applicable(entry, context);
    if entry.kind == Rule::AdapterFlowBypass && !context.input.flow_analysis.policy_configured {
        return RuleExecution {
            status: CoverageStatus::NotApplicable,
            maturity: "preview".into(),
            enabled_source: reforge_schema::RuleActivation::Internal,
            observations: Vec::new(),
            limitations: vec![CoverageLimitation {
                code: "policy_not_configured".into(),
                count: 1,
                message: "no adapter boundary policy is configured".into(),
            }],
        };
    }
    if entry.kind == Rule::ArchitectureContract && !context.input.architecture_configured {
        return RuleExecution {
            status: CoverageStatus::NotApplicable,
            maturity: "preview".into(),
            enabled_source: reforge_schema::RuleActivation::Internal,
            observations: Vec::new(),
            limitations: vec![CoverageLimitation {
                code: "policy_not_configured".into(),
                count: 1,
                message: "no architecture contract policy is configured".into(),
            }],
        };
    }
    if !applicable {
        return RuleExecution {
            status: CoverageStatus::NotApplicable,
            maturity: "preview".into(),
            enabled_source: reforge_schema::RuleActivation::Internal,
            observations: Vec::new(),
            limitations: Vec::new(),
        };
    }
    let limitations = rule_limitations(entry, context);
    RuleExecution {
        status: if limitations.is_empty() {
            CoverageStatus::Observed
        } else {
            CoverageStatus::Partial
        },
        maturity: "preview".into(),
        enabled_source: reforge_schema::RuleActivation::Internal,
        observations: vec![CoverageObservation {
            name: entry.observation_source.metric_name().into(),
            count: observation_count(entry, context),
            unit: entry.observation_source.unit().into(),
        }],
        limitations,
    }
}

fn is_language_neutral(entry: &RuleSpec) -> bool {
    entry
        .language_capabilities
        .contains_key("language_neutral_paths")
        || entry.language_capabilities.contains_key("repository")
}

fn rule_supports_path(entry: &RuleSpec, path: &Path) -> bool {
    if entry.kind == Rule::CommentHygiene {
        return crate::api::comments::supports_comments(path)
            && crate::lang::adapter_for_path(path).is_some();
    }
    if is_language_neutral(entry) {
        return true;
    }
    detected_language(path).is_some_and(|lang| entry.language_capabilities.contains_key(&lang))
}

fn unsupported_language_label(entry: &RuleSpec, path: &Path) -> Option<String> {
    if entry.kind == Rule::CommentHygiene
        && path.extension().and_then(|ext| ext.to_str()) == Some("vue")
    {
        return Some("vue".into());
    }
    detected_language(path)
}

fn observation_count(entry: &RuleSpec, context: &CoverageContext<'_, '_>) -> usize {
    match entry.kind {
        Rule::CommentHygiene => context
            .input
            .parsed_sources
            .iter()
            .filter(|parsed| crate::api::comments::supports_comments(&parsed.file.path))
            .count(),
        Rule::AdapterFlowBypass => context.input.flow_analysis.protected_sources_evaluated,
        Rule::ExcessiveRelay | Rule::FlowFanOut => {
            context.input.flow_analysis.relay_sources_evaluated
        }
        _ => match entry.observation_source {
            ObservationSource::Repositories => 1,
            ObservationSource::Directories => {
                if is_language_neutral(entry) {
                    context.input.stats.directories_scanned
                } else {
                    context
                        .input
                        .source_files
                        .iter()
                        .filter(|source| rule_supports_path(entry, &source.path))
                        .map(|source| {
                            Path::new(&source.display_path)
                                .parent()
                                .map(|parent| parent.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        })
                        .collect::<BTreeSet<_>>()
                        .len()
                }
            }
            ObservationSource::Files => {
                if is_language_neutral(entry) {
                    context.input.stats.source_files_analyzed
                } else {
                    context
                        .input
                        .source_files
                        .iter()
                        .filter(|source| rule_supports_path(entry, &source.path))
                        .count()
                }
            }
            ObservationSource::Functions => context
                .input
                .functions
                .iter()
                .filter(|function| rule_supports_path(entry, Path::new(&function.path)))
                .count(),
            ObservationSource::Types => context
                .input
                .types
                .iter()
                .filter(|ty| rule_supports_path(entry, Path::new(&ty.path)))
                .count(),
            ObservationSource::FunctionPairs => {
                context.input.similarity_comparisons.total_candidate_pairs
            }
            ObservationSource::DependencyNodes => context
                .input
                .dependency_nodes
                .iter()
                .filter(|node| rule_supports_path(entry, Path::new(&node.path)))
                .count(),
            ObservationSource::DataflowSources => 0,
        },
    }
}

fn rule_limitations(
    entry: &RuleSpec,
    context: &CoverageContext<'_, '_>,
) -> Vec<CoverageLimitation> {
    let mut limitations = Vec::new();
    let (parse_failures, source_failures) = relevant_failure_counts(entry, context);
    if detector_requires_parse(entry) && parse_failures > 0 {
        limitations.push(CoverageLimitation {
            code: "parse_failure".into(),
            count: parse_failures,
            message: "source files could not be parsed".into(),
        });
    }
    if source_failures > 0 {
        limitations.push(CoverageLimitation {
            code: "source_read_failure".into(),
            count: source_failures,
            message: "source files could not be read".into(),
        });
    }
    if let Some(unsupported) = unsupported_language_limitation(entry, context) {
        limitations.push(unsupported);
    }
    append_graph_and_flow_limitations(entry.kind, context, &mut limitations);
    limitations
}

fn append_graph_and_flow_limitations(
    kind: Rule,
    context: &CoverageContext<'_, '_>,
    limitations: &mut Vec<CoverageLimitation>,
) {
    if is_dependency_graph_rule(kind) && context.input.unresolved_dependency_edges > 0 {
        limitations.push(CoverageLimitation {
            code: "unresolved_dependency_edge".into(),
            count: context.input.unresolved_dependency_edges,
            message: "dependency edges could not be resolved".into(),
        });
    }
    if !is_dataflow_rule(kind) {
        return;
    }
    if context.input.flow_analysis.unresolved_edges > 0 {
        limitations.push(CoverageLimitation {
            code: "unresolved_flow_edge".into(),
            count: context.input.flow_analysis.unresolved_edges,
            message: "flow edges could not be resolved exactly".into(),
        });
    }
    if context.input.flow_analysis.truncated_paths > 0 {
        limitations.push(CoverageLimitation {
            code: "truncated_flow_path".into(),
            count: context.input.flow_analysis.truncated_paths,
            message: "flow path search reached a configured budget".into(),
        });
    }
}

fn unsupported_language_limitation(
    entry: &RuleSpec,
    context: &CoverageContext<'_, '_>,
) -> Option<CoverageLimitation> {
    if is_language_neutral(entry) {
        return None;
    }
    let mut count: usize = 0;
    let mut languages = BTreeSet::new();
    for path in context
        .input
        .source_files
        .iter()
        .map(|source| source.path.as_path())
        .chain(
            context
                .input
                .source_failures
                .iter()
                .map(|failure| Path::new(failure.path.as_str())),
        )
    {
        if !rule_supports_path(entry, path) {
            count += 1;
            if let Some(lang) = unsupported_language_label(entry, path) {
                languages.insert(lang);
            }
        }
    }
    if count == 0 {
        return None;
    }
    let language_list = languages.into_iter().collect::<Vec<_>>().join(", ");
    Some(CoverageLimitation {
        code: "unsupported_language".into(),
        count,
        message: format!(
            "rule does not analyze {count} source file(s) in unsupported language(s): {language_list}"
        ),
    })
}

fn relevant_failure_counts(
    entry: &RuleSpec,
    context: &CoverageContext<'_, '_>,
) -> (usize, usize) {
    let parse_failures = context
        .input
        .parse_failures
        .iter()
        .filter(|failure| failure_relevant(entry, &failure.path, Some(&failure.language)))
        .count();
    let source_failures = context
        .input
        .source_failures
        .iter()
        .filter(|failure| {
            failure_relevant(
                entry,
                &failure.path,
                detected_language(Path::new(&failure.path)).as_deref(),
            )
        })
        .count();
    (parse_failures, source_failures)
}

fn failure_relevant(entry: &RuleSpec, path: &str, language: Option<&str>) -> bool {
    if entry.kind == Rule::CommentHygiene {
        return rule_supports_path(entry, Path::new(path));
    }
    is_language_neutral(entry)
        || language.is_some_and(|language| entry.language_capabilities.contains_key(language))
}

fn detector_requires_parse(entry: &RuleSpec) -> bool {
    use ObservationSource as O;
    matches!(
        entry.observation_source,
        O::Functions | O::Types | O::FunctionPairs | O::DataflowSources
    ) || entry
        .language_capabilities
        .keys()
        .any(|language| !matches!(language.as_str(), "repository" | "language_neutral_paths"))
}

fn detector_is_applicable(entry: &RuleSpec, detected_languages: &BTreeSet<String>) -> bool {
    entry.language_capabilities.keys().any(|language| {
        matches!(language.as_str(), "repository" | "language_neutral_paths")
            || detected_languages.contains(language)
    })
}

fn detector_runtime_applicable(entry: &RuleSpec, context: &CoverageContext<'_, '_>) -> bool {
    if entry.kind == Rule::CommentHygiene {
        return context
            .input
            .source_files
            .iter()
            .any(|source| rule_supports_path(entry, &source.path))
            || context
                .input
                .source_failures
                .iter()
                .any(|failure| rule_supports_path(entry, Path::new(&failure.path)));
    }
    detector_is_applicable(entry, context.detected_languages)
}

fn is_dataflow_rule(kind: Rule) -> bool {
    matches!(
        kind,
        Rule::AdapterFlowBypass | Rule::ExcessiveRelay | Rule::FlowFanOut
    )
}

fn is_dependency_graph_rule(kind: Rule) -> bool {
    matches!(kind, Rule::DependencyCycle | Rule::DependencyHub)
}

pub(super) fn detected_language(path: &Path) -> Option<String> {
    crate::lang::language_name_for_path(path).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detectors::manifest::rule_registry;
    use crate::detectors::similarity::SimilarityComparisonStats;
    use crate::model::FlowAnalysisSummary;
    use std::path::Path;

    #[test]
    fn detects_bash_and_powershell_coverage_languages() {
        let files = vec![
            SourceFile::new("scripts/build.sh", ""),
            SourceFile::new("scripts/install.bash", ""),
            SourceFile::new("scripts/deploy.ps1", ""),
            SourceFile::new("scripts/module.psm1", ""),
        ];

        let languages = coverage_languages(&files, &[]);

        assert!(languages.contains("bash"));
        assert!(languages.contains("powershell"));
        assert_eq!(detected_language(Path::new("module.psd1")), None);
    }

    #[test]
    fn scopes_rule_observations_and_marks_partial_on_unsupported_languages() {
        let files = vec![
            SourceFile::new("src/app.py", "def a(): pass\n"),
            SourceFile::new("src/lib.rs", "fn b() {}\n"),
            SourceFile::new("src/main.go", "package main\nfunc c() {}\n"),
        ];
        let functions = vec![
            FunctionRawMetric {
                path: "src/app.py".into(),
                name: "a".into(),
                line: 1,
                loc: 1,
                complexity: 1,
                nesting_depth: 0,
                parameter_count: 0,
                is_test: false,
            },
            FunctionRawMetric {
                path: "src/lib.rs".into(),
                name: "b".into(),
                line: 1,
                loc: 1,
                complexity: 1,
                nesting_depth: 0,
                parameter_count: 0,
                is_test: false,
            },
            FunctionRawMetric {
                path: "src/main.go".into(),
                name: "c".into(),
                line: 2,
                loc: 1,
                complexity: 1,
                nesting_depth: 0,
                parameter_count: 0,
                is_test: false,
            },
        ];
        let dep_nodes = vec![
            DependencyGraphNode {
                path: "src/app.py".into(),
                fan_in: 0,
                fan_out: 0,
            },
            DependencyGraphNode {
                path: "src/lib.rs".into(),
                fan_in: 0,
                fan_out: 0,
            },
            DependencyGraphNode {
                path: "src/main.go".into(),
                fan_in: 0,
                fan_out: 0,
            },
        ];
        let stats = RunStats {
            source_files_discovered: 3,
            source_files_analyzed: 3,
            directories_scanned: 1,
            function_candidates: 0,
        };
        let result = coverage(CoverageProjectionInput {
            manifest: rule_registry(),
            stats: &stats,
            source_files: &files,
            parsed_sources: &[],
            functions: &functions,
            types: &[],
            dependency_nodes: &dep_nodes,
            parse_failures: &[],
            source_failures: &[],
            unresolved_dependency_edges: 0,
            flow_analysis: &FlowAnalysisSummary::default(),
            similarity_comparisons: &SimilarityComparisonStats::default(),
            architecture_configured: false,
        });

        let redefined = &result[&Rule::RedefinedName];
        assert_eq!(redefined.status, CoverageStatus::Partial);
        assert_eq!(redefined.observations[0].count, 1);
        assert_eq!(redefined.limitations[0].code, "unsupported_language");
        assert_eq!(redefined.limitations[0].count, 2);

        let dep_cycle = &result[&Rule::DependencyCycle];
        assert_eq!(dep_cycle.status, CoverageStatus::Partial);
        assert_eq!(dep_cycle.observations[0].count, 2);
        assert_eq!(dep_cycle.limitations[0].code, "unsupported_language");
        assert_eq!(dep_cycle.limitations[0].count, 1);

        let large_file = &result[&Rule::LargeFile];
        assert_eq!(large_file.status, CoverageStatus::Observed);
        assert_eq!(large_file.observations[0].count, 3);
        assert!(large_file.limitations.is_empty());
    }
}
