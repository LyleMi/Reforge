mod analysis;
mod function_detections;
mod low_module_cohesion;
mod parameters;
mod python_calls;
mod redefined_name;
mod syntax_metrics;

use analysis::*;
use function_detections::*;
use low_module_cohesion::scan_low_module_cohesion;
use parameters::*;
use syntax_metrics::*;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use tree_sitter::Node;

#[cfg(test)]
use crate::detectors::similarity::parse_source_files;
use crate::detectors::similarity::{ParsedSourceFile, SourceFile};
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::lang::{IDENTIFIER_KIND, LanguageFamily, NAME_FIELD, adapter_for_path};
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, RelatedLocation, Rule};
use crate::scan::asmdef::is_test_source;

pub(crate) const RULES: &[Rule] = &[
    Rule::LongFunction,
    Rule::ComplexFunction,
    Rule::DeepNesting,
    Rule::ManyParameters,
    Rule::LargeType,
    Rule::LargePublicSurface,
    Rule::ImportHeavyFile,
    Rule::FunctionProliferation,
    Rule::LowModuleCohesion,
    Rule::RedefinedName,
    Rule::RepeatedLiteral,
    Rule::RepeatedErrorPattern,
    Rule::TestDuplication,
    Rule::HappyPathOnlyTests,
    Rule::FileNamingDrift,
    Rule::DirectoryDrift,
    Rule::DataClump,
];

#[derive(Debug, Clone)]
pub struct StructureOptions {
    pub max_function_lines: usize,
    pub max_function_complexity: usize,
    pub max_nesting_depth: usize,
    pub max_function_parameters: usize,
    pub max_type_lines: usize,
    pub max_type_members: usize,
    pub max_imports: usize,
    pub max_public_items: usize,
    pub max_functions_per_file: usize,
    pub max_functions_per_100_lines: usize,
    pub max_small_function_ratio: usize,
    pub min_module_functions: usize,
    pub min_clustered_function_percent: usize,
    pub min_repeated_literal_occurrences: usize,
    pub min_data_clump_occurrences: usize,
    pub max_dir_files: usize,
    pub include_test_structure: bool,
}

#[derive(Debug, Clone)]
struct FunctionMetric {
    name: String,
    is_anonymous: bool,
    callable_depth: usize,
    is_module_scope: bool,
    line: usize,
    lines: usize,
    parameter_count: usize,
    parameter_names: Vec<String>,
    complexity: usize,
    nesting_depth: usize,
    direct_calls: BTreeSet<String>,
    shadowed_call_names: BTreeSet<String>,
}

#[derive(Debug, Clone)]
struct TypeMetric {
    name: String,
    line: usize,
    lines: usize,
    members: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawStructureFileMetric {
    pub path: String,
    pub imports: usize,
    pub public_items: usize,
    pub is_test: bool,
    pub functions: Vec<RawStructureFunctionMetric>,
    pub types: Vec<RawStructureTypeMetric>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawStructureFunctionMetric {
    pub path: String,
    pub name: String,
    pub line: usize,
    pub loc: usize,
    pub complexity: usize,
    pub nesting_depth: usize,
    pub parameter_count: usize,
    pub is_test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawStructureTypeMetric {
    pub path: String,
    pub name: String,
    pub line: usize,
    pub loc: usize,
    pub member_count: usize,
    pub is_test: bool,
}

type Occurrence = RelatedLocation;

const FUNCTION_DENSITY_LINE_UNIT: usize = 100;
const MIN_TEST_SETUP_OCCURRENCES: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FileNamingStyle {
    SnakeCase,
    KebabCase,
    PascalCase,
    CamelCase,
    Lowercase,
    DotSeparated,
    Mixed,
}

#[derive(Debug, Default)]
struct NamingDirectory {
    display_path: String,
    styles: BTreeMap<FileNamingStyle, Vec<Occurrence>>,
}

#[derive(Debug, Default)]
struct FileSignals {
    detections: Vec<DetectedEvidence>,
    literals: Vec<(String, Occurrence)>,
    error_patterns: Vec<(String, Occurrence)>,
    data_clumps: Vec<(String, Occurrence)>,
    test_setups: Vec<(String, Occurrence)>,
    happy_path_test_files: Vec<(usize, Vec<Occurrence>)>,
    naming_directories: BTreeMap<PathBuf, NamingDirectory>,
    directory_files: BTreeMap<PathBuf, BTreeSet<String>>,
}

#[derive(Debug, Default)]
struct ProductionAstSignals {
    functions: Vec<FunctionMetric>,
    types: Vec<TypeMetric>,
}

#[derive(Debug, Clone, Copy)]
struct StructureTraversal<'a> {
    source: &'a str,
    family: LanguageFamily,
    include_test_structure: bool,
}

struct StructureSignalCollector<'a, 'signals> {
    file: &'a SourceFile,
    traversal: StructureTraversal<'a>,
    signals: &'signals mut FileSignals,
}

#[cfg(test)]
pub fn scan_structure(
    files: &[SourceFile],
    options: &StructureOptions,
) -> Result<Vec<DetectedEvidence>> {
    let parsed_files = parse_source_files(files)?;
    scan_parsed_structure(&parsed_files, options)
}

pub(crate) fn scan_parsed_structure(
    files: &[ParsedSourceFile],
    options: &StructureOptions,
) -> Result<Vec<DetectedEvidence>> {
    let mut signals = FileSignals::default();

    for file in files {
        collect_file_naming_style(&file.file, &mut signals);

        if file.family == LanguageFamily::Python {
            redefined_name::scan(file, &mut signals.detections);
        }
        let is_test = is_test_source(&file.file.path);
        if !is_test || options.include_test_structure {
            scan_production_file(file, options, &mut signals);
        }

        if is_test {
            collect_test_setup_patterns(&file.file, file.tree.root_node(), &mut signals);
            collect_happy_path_test_risk(&file.file, file.family, &mut signals);
        }
    }

    signals.detections.extend(group_occurrences(
        signals.literals,
        options.min_repeated_literal_occurrences,
        Rule::RepeatedLiteral,
        |literal, count| format!("literal {literal:?} is repeated {count} times"),
    ));
    signals.detections.extend(group_occurrences(
        signals.error_patterns,
        options.min_repeated_literal_occurrences,
        Rule::RepeatedErrorPattern,
        |_, count| format!("error-handling pattern is repeated {count} times"),
    ));
    signals.detections.extend(group_occurrences(
        signals.data_clumps,
        options.min_data_clump_occurrences,
        Rule::DataClump,
        |clump, count| format!("parameter group ({clump}) appears in {count} functions"),
    ));
    signals.detections.extend(group_occurrences(
        signals.test_setups,
        options
            .min_data_clump_occurrences
            .max(MIN_TEST_SETUP_OCCURRENCES),
        Rule::TestDuplication,
        |_, count| format!("test setup pattern is repeated {count} times"),
    ));
    signals
        .detections
        .extend(happy_path_test_detections(signals.happy_path_test_files));
    signals
        .detections
        .extend(file_naming_drift_detections(&signals.naming_directories));
    signals.detections.extend(directory_drift_detections(
        &signals.directory_files,
        options,
    ));

    Ok(signals.detections)
}

pub(crate) fn collect_raw_structure_metrics(
    files: &[ParsedSourceFile],
) -> Vec<RawStructureFileMetric> {
    files
        .iter()
        .map(|file| {
            let root = file.tree.root_node();
            let is_test = is_test_source(&file.file.path);
            let traversal = StructureTraversal {
                source: &file.file.source,
                family: file.family,
                include_test_structure: true,
            };
            let mut signals = FileSignals::default();
            let ast_signals =
                collect_production_ast_signals(&file.file, root, traversal, &mut signals);
            let path = file.file.display_path.clone();
            RawStructureFileMetric {
                path: path.clone(),
                imports: count_imports(root, file.family, &file.file.source),
                public_items: count_public_items(root, traversal),
                is_test,
                functions: ast_signals
                    .functions
                    .into_iter()
                    .map(|function| RawStructureFunctionMetric {
                        path: path.clone(),
                        name: function.name,
                        line: function.line,
                        loc: function.lines,
                        complexity: function.complexity,
                        nesting_depth: function.nesting_depth,
                        parameter_count: function.parameter_count,
                        is_test,
                    })
                    .collect(),
                types: ast_signals
                    .types
                    .into_iter()
                    .map(|type_metric| RawStructureTypeMetric {
                        path: path.clone(),
                        name: type_metric.name,
                        line: type_metric.line,
                        loc: type_metric.lines,
                        member_count: type_metric.members,
                        is_test,
                    })
                    .collect(),
            }
        })
        .collect()
}

pub fn is_supported_structure_source(path: &Path) -> bool {
    adapter_for_path(path).is_some()
}

fn scan_production_file(
    parsed: &ParsedSourceFile,
    options: &StructureOptions,
    signals: &mut FileSignals,
) {
    let file = &parsed.file;
    let root = parsed.tree.root_node();
    let traversal = StructureTraversal {
        source: &file.source,
        family: parsed.family,
        include_test_structure: options.include_test_structure,
    };

    let ast_signals = collect_production_ast_signals(file, root, traversal, signals);
    scan_function_metrics(file, &ast_signals.functions, options, signals);
    scan_type_metrics(file, &ast_signals.types, options, signals);
    scan_file_metrics(file, root, traversal, options, signals);
    scan_function_proliferation(file, root, &ast_signals.functions, options, signals);
    if matches!(
        traversal.family,
        LanguageFamily::JavaScriptTypeScript | LanguageFamily::Python
    ) {
        let rebound = if traversal.family == LanguageFamily::Python {
            python_calls::module_rebindings(root, &file.source)
        } else {
            BTreeSet::new()
        };
        scan_low_module_cohesion(file, &ast_signals.functions, &rebound, options, signals);
    }
    collect_directory_concepts(file, traversal.family, signals);
}

fn collect_production_ast_signals(
    file: &SourceFile,
    root: Node<'_>,
    traversal: StructureTraversal<'_>,
    signals: &mut FileSignals,
) -> ProductionAstSignals {
    let mut ast_signals = ProductionAstSignals::default();
    let mut collector = StructureSignalCollector {
        file,
        traversal,
        signals,
    };
    collect_production_ast_signals_from(root, traversal, &mut collector, &mut ast_signals, 0);
    ast_signals
}

fn collect_production_ast_signals_from(
    node: Node<'_>,
    traversal: StructureTraversal<'_>,
    collector: &mut StructureSignalCollector<'_, '_>,
    ast_signals: &mut ProductionAstSignals,
    callable_depth: usize,
) {
    if should_skip_rust_test_module(node, traversal) {
        return;
    }

    let parts = function_parts(node, traversal);
    if let Some(parts) = parts.as_ref() {
        let parameter_names = parameter_names(parts.parameters, traversal.source, traversal.family);
        let mut shadowed_call_names = parameter_names.iter().cloned().collect();
        collect_local_call_bindings(parts.body, traversal, &mut shadowed_call_names, true);
        ast_signals.functions.push(FunctionMetric {
            name: parts.name.clone(),
            is_anonymous: parts.is_anonymous,
            callable_depth,
            is_module_scope: is_module_scope_callable(node, traversal.family),
            line: node.start_position().row + 1,
            lines: node_line_span(node),
            parameter_count: parameter_names.len(),
            parameter_names,
            complexity: complexity(parts.body, traversal),
            nesting_depth: max_nesting_depth(parts.body, 0),
            direct_calls: direct_identifier_calls(parts.body, traversal),
            shadowed_call_names,
        });
    }

    if let Some(metric) = type_metric(node, traversal) {
        ast_signals.types.push(metric);
    }

    collector.collect_literal_occurrence(node);
    collector.collect_error_occurrence(node);

    let mut cursor = node.walk();
    let child_callable_depth = callable_depth + usize::from(parts.is_some());
    for child in node.children(&mut cursor) {
        collect_production_ast_signals_from(
            child,
            traversal,
            collector,
            ast_signals,
            child_callable_depth,
        );
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "../../structure_cohesion_tests.rs"]
mod cohesion_tests;
