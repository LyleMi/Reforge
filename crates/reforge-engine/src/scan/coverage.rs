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
    source_files
        .iter()
        .map(|s| s.path.as_path())
        .chain(source_failures.iter().map(|f| Path::new(f.path.as_str())))
        .filter_map(detected_language)
        .collect()
}

impl CoverageContext<'_> {
    fn rule_execution(&self, entry: &RuleSpec) -> RuleExecution {
        let maturity = entry.maturity;
        let missing_policy = matches!(
            entry.coverage_policy,
            CoveragePolicyRequirement::ArchitectureContract
        ) && !self.architecture_configured;
        if missing_policy {
            return RuleExecution {
                status: CoverageStatus::NotApplicable,
                maturity,
                enabled_source: reforge_schema::RuleActivation::Internal,
                observations: Vec::new(),
                limitations: vec![CoverageLimitation {
                    code: "policy_not_configured".into(),
                    count: 1,
                    message: "no architecture contract policy is configured".into(),
                }],
            };
        }
        if !self.detector_runtime_applicable(entry) {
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

    fn observation_count(&self, entry: &RuleSpec) -> usize {
        match entry.observation_source {
            ObservationSource::Repositories => 1,
            ObservationSource::Directories if is_language_neutral(entry) => {
                self.scan.stats.directories_scanned
            }
            ObservationSource::Directories => self
                .scan
                .codebase_sources
                .iter()
                .filter(|s| rule_supports_path(entry, &s.path))
                .map(|s| {
                    Path::new(&s.display_path)
                        .parent()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default()
                })
                .collect::<BTreeSet<_>>()
                .len(),
            ObservationSource::Files if is_language_neutral(entry) => {
                self.scan.stats.source_files_analyzed
            }
            ObservationSource::Files => self
                .scan
                .codebase_sources
                .iter()
                .filter(|s| rule_supports_path(entry, &s.path))
                .count(),
            ObservationSource::Functions => self
                .scan
                .raw_metrics
                .functions
                .iter()
                .filter(|f| !f.is_test && rule_supports_path(entry, Path::new(&f.path)))
                .count(),
            ObservationSource::Types => self
                .scan
                .raw_metrics
                .types
                .iter()
                .filter(|t| !t.is_test && rule_supports_path(entry, Path::new(&t.path)))
                .count(),
            ObservationSource::DependencyNodes => self
                .scan
                .dependency_graph
                .nodes
                .iter()
                .filter(|n| rule_supports_path(entry, Path::new(&n.path)))
                .count(),
        }
    }

    fn rule_limitations(&self, entry: &RuleSpec) -> Vec<CoverageLimitation> {
        let mut limitations = Vec::new();
        let parse_failures = self
            .scan
            .parse_failures
            .iter()
            .filter(|f| failure_relevant(entry, Some(&f.language)))
            .count();
        let source_failures = self
            .scan
            .source_failures
            .iter()
            .filter(|f| failure_relevant(entry, detected_language(Path::new(&f.path)).as_deref()))
            .count();
        if entry.requires_ast && parse_failures > 0 {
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
        if entry.observation_source == ObservationSource::DependencyNodes
            && self.scan.unresolved_dependency_edges > 0
        {
            limitations.push(CoverageLimitation {
                code: "unresolved_dependency_edge".into(),
                count: self.scan.unresolved_dependency_edges,
                message: "dependency edges could not be resolved".into(),
            });
        }
        limitations
    }

    fn unsupported_language_limitation(&self, entry: &RuleSpec) -> Option<CoverageLimitation> {
        if is_language_neutral(entry) {
            return None;
        }
        let mut count = 0usize;
        let mut languages = BTreeSet::new();
        for path in self
            .scan
            .codebase_sources
            .iter()
            .map(|s| s.path.as_path())
            .chain(
                self.scan
                    .source_failures
                    .iter()
                    .map(|f| Path::new(f.path.as_str())),
            )
        {
            if let Some(lang) = detected_language(path)
                && !entry.language_capabilities.contains_key(&lang)
            {
                count += 1;
                languages.insert(lang);
            }
        }
        if count == 0 {
            return None;
        }
        let list = languages.into_iter().collect::<Vec<_>>().join(", ");
        Some(CoverageLimitation {
            code: "unsupported_language".into(),
            count,
            message: format!(
                "rule does not analyze {count} source file(s) in unsupported language(s): {list}"
            ),
        })
    }

    fn detector_runtime_applicable(&self, entry: &RuleSpec) -> bool {
        entry.language_capabilities.keys().any(|lang| {
            matches!(lang.as_str(), "repository" | "language_neutral_paths")
                || self.detected_languages.contains(lang)
        }) || self
            .scan
            .source_failures
            .iter()
            .any(|f| detected_language(Path::new(&f.path)).is_none())
    }
}

fn is_language_neutral(entry: &RuleSpec) -> bool {
    entry
        .language_capabilities
        .contains_key("language_neutral_paths")
        || entry.language_capabilities.contains_key("repository")
}

fn rule_supports_path(entry: &RuleSpec, path: &Path) -> bool {
    is_language_neutral(entry)
        || detected_language(path)
            .is_some_and(|lang| entry.language_capabilities.contains_key(&lang))
}

fn failure_relevant(entry: &RuleSpec, language: Option<&str>) -> bool {
    is_language_neutral(entry)
        || language.is_none_or(|lang| entry.language_capabilities.contains_key(lang))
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
        TypeRawMetric,
    };

    #[test]
    fn scopes_observations_excludes_test_metrics_and_reports_limitations() {
        let fn_m = |path: &str, name: &str, is_test| FunctionRawMetric {
            path: path.into(),
            name: name.into(),
            line: 1,
            loc: 1,
            complexity: 1,
            nesting_depth: 0,
            parameter_count: 0,
            is_test,
        };
        let ty_m = |path: &str, name: &str, is_test| TypeRawMetric {
            path: path.into(),
            name: name.into(),
            line: 1,
            loc: 1,
            member_count: 0,
            is_test,
        };
        let scan = WorkspaceIndex {
            stats: RunStats {
                source_files_discovered: 3,
                source_files_analyzed: 3,
                directories_scanned: 1,
            },
            codebase_sources: vec![
                SourceFile::new("src/app.py", "def a(): pass\n"),
                SourceFile::new("src/lib.rs", "fn b() {}\n"),
                SourceFile::new("src/main.go", "package main\nfunc c() {}\n"),
            ],
            raw_metrics: RawMetrics {
                functions: vec![
                    fn_m("src/app.py", "a", false),
                    fn_m("src/lib.rs", "b", false),
                    fn_m("src/lib.rs", "inline_test", true),
                ],
                types: vec![
                    ty_m("src/lib.rs", "Prod", false),
                    ty_m("tests/it.rs", "T", true),
                ],
                ..Default::default()
            },
            dependency_graph: DependencyGraphSnapshot {
                nodes: ["src/app.py", "src/lib.rs", "src/main.go"]
                    .into_iter()
                    .map(|p| DependencyGraphNode {
                        path: p.into(),
                        fan_in: 0,
                        fan_out: 0,
                    })
                    .collect(),
                ..Default::default()
            },
            source_failures: vec![SourceFailure {
                path: "src/locked".into(),
                reason: crate::model::SourceFailureReason::IoError,
            }],
            ..Default::default()
        };
        let result = coverage(&scan, rule_registry(), false);

        assert_eq!(result[&Rule::RedefinedName].observations[0].count, 1);
        assert_eq!(result[&Rule::DependencyCycle].observations[0].count, 2);
        assert_eq!(result[&Rule::LargeFile].observations[0].count, 3);
        assert_eq!(result[&Rule::LongFunction].observations[0].count, 2);
        assert_eq!(result[&Rule::LargeType].observations[0].count, 1);
        assert!(
            result[&Rule::RedefinedName]
                .limitations
                .iter()
                .any(|l| l.code == "unsupported_language" && l.count == 2)
        );
        let lf = &result[&Rule::LongFunction];
        assert_eq!(lf.status, CoverageStatus::Partial);
        assert!(
            lf.limitations
                .iter()
                .any(|l| l.code == "source_read_failure" && l.count == 1)
        );
        assert!(
            !lf.limitations
                .iter()
                .any(|l| l.code == "unsupported_language")
        );
    }
}
