use std::collections::BTreeMap;
use std::path::Path;

use reforge_schema::{
    CoverageLimitation, CoverageObservation, CoverageStatus, LIMITATION_POLICY_NOT_CONFIGURED,
    LIMITATION_UNSUPPORTED_LANGUAGE, RuleExecution,
};

use crate::config::Config;
use crate::lang::language_name_for_path;
use crate::manifest::RuleSpec;
use crate::model::{
    ObservationSource, Rule, RuleConfigBinding, parse_failure_limitation,
    source_read_failure_limitation,
};

use super::{ExecutionPlan, WorkspaceIndex};

pub(super) fn coverage(
    scan: &WorkspaceIndex,
    manifest: &[RuleSpec],
    plan: ExecutionPlan,
    config: &Config,
) -> BTreeMap<Rule, RuleExecution> {
    let mut language_source_counts = BTreeMap::<&'static str, usize>::new();
    for s in &scan.codebase_sources {
        if let Some(lang) = language_name_for_path(&s.path) {
            *language_source_counts.entry(lang).or_insert(0) += 1;
        }
    }
    let mut language_total_counts = language_source_counts.clone();
    let mut has_unknown_language_source_failure = false;
    for f in &scan.source_failures {
        match language_name_for_path(Path::new(f.path.as_str())) {
            Some(lang) => *language_total_counts.entry(lang).or_insert(0) += 1,
            None => has_unknown_language_source_failure = true,
        }
    }
    let context = CoverageContext {
        scan,
        plan,
        config,
        language_source_counts,
        language_total_counts,
        has_unknown_language_source_failure,
    };
    manifest
        .iter()
        .map(|entry| (entry.kind, context.rule_execution(entry)))
        .collect()
}

struct CoverageContext<'a> {
    scan: &'a WorkspaceIndex,
    plan: ExecutionPlan,
    config: &'a Config,
    language_source_counts: BTreeMap<&'static str, usize>,
    language_total_counts: BTreeMap<&'static str, usize>,
    has_unknown_language_source_failure: bool,
}

impl CoverageContext<'_> {
    fn not_applicable(
        &self,
        entry: &RuleSpec,
        limitations: Vec<CoverageLimitation>,
    ) -> RuleExecution {
        RuleExecution {
            status: CoverageStatus::NotApplicable,
            maturity: entry.maturity,
            enabled_source: self.config.rule_activation(entry.kind),
            observations: Vec::new(),
            limitations,
        }
    }

    fn rule_execution(&self, entry: &RuleSpec) -> RuleExecution {
        if entry.analysis == reforge_schema::ANALYSIS_CODEBASE && !self.plan.wants(entry.kind) {
            return self.not_applicable(entry, Vec::new());
        }
        let missing_policy = entry.config_binding == RuleConfigBinding::Architecture
            && self.config.architecture.is_empty();
        if missing_policy {
            return self.not_applicable(
                entry,
                vec![CoverageLimitation {
                    code: LIMITATION_POLICY_NOT_CONFIGURED.into(),
                    count: 1,
                    message: "no architecture contract policy is configured".into(),
                }],
            );
        }
        if !self.detector_runtime_applicable(entry) {
            return self.not_applicable(entry, Vec::new());
        }
        let limitations = self.rule_limitations(entry);
        RuleExecution {
            status: if limitations.is_empty() {
                CoverageStatus::Observed
            } else {
                CoverageStatus::Partial
            },
            maturity: entry.maturity,
            enabled_source: self.config.rule_activation(entry.kind),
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
            ObservationSource::Files if entry.is_language_neutral() => {
                self.scan.stats.source_files_analyzed
            }
            ObservationSource::Files => self
                .language_source_counts
                .iter()
                .filter(|(lang, _)| entry.supports_language(lang))
                .map(|(_, count)| *count)
                .sum(),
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
                .filter(|path| rule_supports_path(entry, Path::new(path)))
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
            .filter(|f| failure_relevant(entry, language_name_for_path(Path::new(&f.path))))
            .count();
        if entry.requires_ast && parse_failures > 0 {
            limitations.push(parse_failure_limitation(parse_failures));
        }
        if source_failures > 0 {
            limitations.push(source_read_failure_limitation(source_failures));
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
        if entry.is_language_neutral() {
            return None;
        }
        let mut count = 0usize;
        let mut languages = Vec::new();
        for (&lang, &lang_count) in &self.language_total_counts {
            if !entry.supports_language(lang) {
                count += lang_count;
                languages.push(lang);
            }
        }
        if count == 0 {
            return None;
        }
        let list = languages.join(", ");
        Some(CoverageLimitation {
            code: LIMITATION_UNSUPPORTED_LANGUAGE.into(),
            count,
            message: format!(
                "rule does not analyze {count} source file(s) in unsupported language(s): {list}"
            ),
        })
    }

    fn detector_runtime_applicable(&self, entry: &RuleSpec) -> bool {
        entry.is_language_neutral()
            || self
                .language_total_counts
                .keys()
                .any(|lang| entry.supports_language(lang))
            || self.has_unknown_language_source_failure
    }
}

fn rule_supports_path(entry: &RuleSpec, path: &Path) -> bool {
    entry.is_language_neutral()
        || language_name_for_path(path).is_some_and(|lang| entry.supports_language(lang))
}

fn failure_relevant(entry: &RuleSpec, language: Option<&str>) -> bool {
    entry.is_language_neutral() || language.is_none_or(|lang| entry.supports_language(lang))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::SourceFile;
    use crate::manifest::rule_registry;
    use crate::model::{
        DependencyGraphSnapshot, FunctionRawMetric, RawMetrics, RunStats, SourceFailure,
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
                    .map(String::from)
                    .collect(),
                ..Default::default()
            },
            source_failures: vec![SourceFailure {
                path: "src/locked".into(),
                reason: crate::model::SourceFailureReason::IoError,
            }],
            ..Default::default()
        };
        let plan = ExecutionPlan {
            codebase: true,
            collect_raw_metrics: false,
            selected_rules: [true; Rule::ALL.len()],
        };
        let result = coverage(&scan, rule_registry(), plan, &Config::defaults());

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
