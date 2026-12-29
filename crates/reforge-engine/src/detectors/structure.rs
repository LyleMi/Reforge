mod aggregation;
mod function_detections;
mod redefined_name;
mod syntax_metrics;

use aggregation::node_line_span;
use function_detections::{scan_function_metrics, scan_type_metrics};
use syntax_metrics::{complexity, function_parts, max_nesting_depth, type_metric};

use anyhow::Result;
use tree_sitter::Node;

use crate::index::{ParsedSourceFile, is_test_path};
use crate::lang::{LanguageCapability, LanguageFamily};
use crate::model::{DetectedEvidence, Rule};

pub(crate) const RULES: &[Rule] = &[
    Rule::LongFunction,
    Rule::ComplexFunction,
    Rule::DeepNesting,
    Rule::LargeType,
    Rule::RedefinedName,
];

#[derive(Debug, Clone)]
pub struct StructureOptions {
    pub max_function_lines: usize,
    pub max_function_complexity: usize,
    pub max_nesting_depth: usize,
    pub max_type_lines: usize,
    pub max_type_members: usize,
    pub include_test_structure: bool,
}

#[derive(Debug, Clone)]
struct FunctionMetric {
    name: String,
    line: usize,
    lines: usize,
    parameter_count: usize,
    complexity: usize,
    nesting_depth: usize,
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

pub(crate) fn scan_parsed_structure(
    files: &[ParsedSourceFile],
    options: &StructureOptions,
) -> Result<Vec<DetectedEvidence>> {
    let mut detections = Vec::new();

    for file in files {
        let spec = file.family.spec();
        if spec
            .capabilities
            .contains(LanguageCapability::RedefinedName)
        {
            redefined_name::scan(file, &mut detections);
        }
        let is_test = is_test_path(std::path::Path::new(&file.file.display_path));
        if !is_test || options.include_test_structure {
            scan_production_file(file, options, &mut detections);
        }
    }

    Ok(detections)
}

pub(crate) fn collect_raw_structure_metrics(
    files: &[ParsedSourceFile],
) -> Vec<RawStructureFileMetric> {
    files
        .iter()
        .map(|file| {
            let root = file.tree.root_node();
            let spec = file.family.spec();
            let is_test = is_test_path(std::path::Path::new(&file.file.display_path));
            let traversal = StructureTraversal {
                source: &file.file.source,
                family: file.family,
                include_test_structure: true,
            };
            let ast_signals = collect_production_ast_signals(root, traversal);
            let path = file.file.display_path.clone();
            RawStructureFileMetric {
                path: path.clone(),
                imports: spec.count_top_level_imports(root, &file.file.source),
                public_items: spec.count_public_items(
                    root,
                    &file.file.source,
                    traversal.include_test_structure,
                ),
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

fn scan_production_file(
    parsed: &ParsedSourceFile,
    options: &StructureOptions,
    detections: &mut Vec<DetectedEvidence>,
) {
    let file = &parsed.file;
    let root = parsed.tree.root_node();
    let traversal = StructureTraversal {
        source: &file.source,
        family: parsed.family,
        include_test_structure: options.include_test_structure,
    };

    let ast_signals = collect_production_ast_signals(root, traversal);
    scan_function_metrics(file, &ast_signals.functions, options, detections);
    scan_type_metrics(file, &ast_signals.types, options, detections);
}

fn collect_production_ast_signals(
    root: Node<'_>,
    traversal: StructureTraversal<'_>,
) -> ProductionAstSignals {
    let mut ast_signals = ProductionAstSignals::default();
    collect_production_ast_signals_from(root, traversal, &mut ast_signals);
    ast_signals
}

fn collect_production_ast_signals_from(
    node: Node<'_>,
    traversal: StructureTraversal<'_>,
    ast_signals: &mut ProductionAstSignals,
) {
    let spec = traversal.family.spec();
    if !traversal.include_test_structure && (spec.is_inline_test_module)(node, traversal.source) {
        return;
    }

    if let Some(parts) = function_parts(node, traversal) {
        let parameter_count = parts
            .parameters
            .map(|params| spec.extract_parameters(params, traversal.source).len())
            .unwrap_or(0);
        ast_signals.functions.push(FunctionMetric {
            name: parts.name,
            line: node.start_position().row + 1,
            lines: node_line_span(node),
            parameter_count,
            complexity: complexity(parts.body, traversal),
            nesting_depth: max_nesting_depth(parts.body, 0, traversal),
        });
    }

    if let Some(metric) = type_metric(node, traversal) {
        ast_signals.types.push(metric);
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_production_ast_signals_from(child, traversal, ast_signals);
    }
}

#[cfg(test)]
mod tests;
