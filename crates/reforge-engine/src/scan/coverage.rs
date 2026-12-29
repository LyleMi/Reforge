use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use reforge_schema::{CoverageLimitation, CoverageObservation, CoverageStatus, RuleExecution};

use crate::index::SourceFile;
use crate::model::{CoveragePolicyRequirement, ObservationSource, Rule, RuleSpec, SourceFailure};

use super::WorkspaceIndex;

pub(super) fn coverage(
    scan: &WorkspaceIndex,
    manifest: &[RuleSpec],
    architecture_configured: bool,
) -> BTreeMap<Rule, RuleExecution> {
    let context = CoverageContext {
        scan,
        architecture_configured,
        detected_languages: coverage_languages(&scan.codebase_sources, &scan.source_failures),
    };
    manifest
        .iter()
        .map(|entry| (entry.kind, context.rule_execution(entry)))
        .collect()
}

struct CoverageContext<'a> {
    scan: &'a WorkspaceIndex,
    architecture_configured: bool,
    detected_languages: BTreeSet<String>,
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

impl CoverageContext<'_> {
    fn rule_execution(&self, entry: &RuleSpec) -> RuleExecution {
        let applicable = self.detector_runtime_applicable(entry);
        let maturity = entry.maturity.to_schema();
        if let Some(message) = self.missing_policy_message(entry.coverage_policy) {
            return RuleExecution {
                status: CoverageStatus::NotApplicable,
                maturity,
                enabled_source: reforge_schema::RuleActivation::Internal,
                observations: Vec::new(),
                limitations: vec![CoverageLimitation {
                    code: "policy_not_configured".into(),
                    count: 1,
                    message: message.into(),
                }],
            };
        }
        if !applicable {
            return RuleExecution {
                status: CoverageStatus::NotApplicable,
                maturity,
                enabled_source: reforge_schema::RuleActivation::Internal,
                observations: Vec::new(),
                limitations: Vec::new(),
            };
        }
        let limitations = self.rule_limitations(entry);
        RuleExecution {
            status: if limitations.is_empty() {
                CoverageStatus::Observed
            } else {
                CoverageStatus::Partial
            },
            maturity,
            enabled_source: reforge_schema::RuleActivation::Internal,
            observations: vec![CoverageObservation {
                name: entry.observation_source.metric_name().into(),
                count: self.observation_count(entry),
                unit: entry.observation_source.unit().into(),
            }],
            limitations,
        }
    }

    fn missing_policy_message(&self, policy: CoveragePolicyRequirement) -> Option<&'static str> {
        match policy {
            CoveragePolicyRequirement::None => None,
            CoveragePolicyRequirement::ArchitectureContract => (!self.architecture_configured)
                .then_some("no architecture contract policy is configured"),
        }
    }

    fn observation_count(&self, entry: &RuleSpec) -> usize {
        match entry.observation_source {
            ObservationSource::Repositories => 1,
            ObservationSource::Directories => {
                if is_language_neutral(entry) {
                    self.scan.stats.directories_scanned
                } else {
                    self.scan
                        .codebase_sources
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
                    self.scan.stats.source_files_analyzed
                } else {
                    self.scan
                        .codebase_sources
                        .iter()
                        .filter(|source| rule_supports_path(entry, &source.path))
                        .count()
                }
            }
            ObservationSource::Functions => self
                .scan
                .raw_metrics
                .functions
                .iter()
                .filter(|function| rule_supports_path(entry, Path::new(&function.path)))
                .count(),
            ObservationSource::Types => self
                .scan
                .raw_metrics
                .types
                .iter()
                .filter(|ty| rule_supports_path(entry, Path::new(&ty.path)))
                .count(),
            ObservationSource::FunctionPairs => 0,
            ObservationSource::DependencyNodes => self
                .scan
                .dependency_graph
                .nodes
                .iter()
                .filter(|node| rule_supports_path(entry, Path::new(&node.path)))
                .count(),
        }
    }

    fn rule_limitations(&self, entry: &RuleSpec) -> Vec<CoverageLimitation> {
        let mut limitations = Vec::new();
        let (parse_failures, source_failures) = self.relevant_failure_counts(entry);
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
        if let Some(unsupported) = self.unsupported_language_limitation(entry) {
            limitations.push(unsupported);
        }
        self.append_graph_limitations(entry, &mut limitations);
        limitations
    }

    fn append_graph_limitations(
        &self,
        entry: &RuleSpec,
        limitations: &mut Vec<CoverageLimitation>,
    ) {
        if entry.observation_source == ObservationSource::DependencyNodes
            && self.scan.unresolved_dependency_edges > 0
        {
            limitations.push(CoverageLimitation {
                code: "unresolved_dependency_edge".into(),
                count: self.scan.unresolved_dependency_edges,
                message: "dependency edges could not be resolved".into(),
            });
        }
    }

    fn unsupported_language_limitation(&self, entry: &RuleSpec) -> Option<CoverageLimitation> {
        if is_language_neutral(entry) {
            return None;
        }
        let mut count: usize = 0;
        let mut languages = BTreeSet::new();
        for path in self
            .scan
            .codebase_sources
            .iter()
            .map(|source| source.path.as_path())
            .chain(
                self.scan
                    .source_failures
                    .iter()
                    .map(|failure| Path::new(failure.path.as_str())),
            )
        {
            if !rule_supports_path(entry, path) {
                count += 1;
                if let Some(lang) = detected_language(path) {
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

    fn relevant_failure_counts(&self, entry: &RuleSpec) -> (usize, usize) {
        let parse_failures = self
            .scan
            .parse_failures
            .iter()
            .filter(|failure| failure_relevant(entry, &failure.path, Some(&failure.language)))
            .count();
        let source_failures = self
            .scan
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

    fn detector_runtime_applicable(&self, entry: &RuleSpec) -> bool {
        detector_is_applicable(entry, &self.detected_languages)
    }
}

fn is_language_neutral(entry: &RuleSpec) -> bool {
    entry
        .language_capabilities
        .contains_key("language_neutral_paths")
        || entry.language_capabilities.contains_key("repository")
}

fn rule_supports_path(entry: &RuleSpec, path: &Path) -> bool {
    if is_language_neutral(entry) {
        return true;
    }
    detected_language(path).is_some_and(|lang| entry.language_capabilities.contains_key(&lang))
}

fn failure_relevant(entry: &RuleSpec, _path: &str, language: Option<&str>) -> bool {
    is_language_neutral(entry)
        || language.is_some_and(|language| entry.language_capabilities.contains_key(language))
}

fn detector_requires_parse(entry: &RuleSpec) -> bool {
    use ObservationSource as O;
    matches!(
        entry.observation_source,
        O::Functions | O::Types | O::FunctionPairs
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

fn detected_language(path: &Path) -> Option<String> {
    crate::lang::language_name_for_path(path).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::rule_registry;
    use crate::model::{
        DependencyGraphNode, DependencyGraphSnapshot, FunctionRawMetric, RawMetrics, RunStats,
    };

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
        let scan = WorkspaceIndex {
            stats,
            codebase_sources: files,
            raw_metrics: RawMetrics {
                functions,
                ..Default::default()
            },
            dependency_graph: DependencyGraphSnapshot {
                nodes: dep_nodes,
                ..Default::default()
            },
            ..Default::default()
        };
        let result = coverage(&scan, rule_registry(), false);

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
