mod function_detections;
mod redefined_name;
mod syntax_metrics;

use function_detections::{scan_function_metrics, scan_type_metrics};
use syntax_metrics::{complexity, function_parts, max_nesting_depth, node_line_span, type_metric};

use anyhow::Result;
use tree_sitter::Node;

use crate::index::{ParsedSourceFile, is_test_path};
use crate::lang::{LanguageCapability, LanguageSpec};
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

#[derive(Debug)]
struct FunctionMetric {
    name: String,
    line: usize,
    lines: usize,
    parameter_count: usize,
    complexity: usize,
    nesting_depth: usize,
}

#[derive(Debug)]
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
struct CollectedAstSignals {
    functions: Vec<(FunctionMetric, bool)>,
    types: Vec<(TypeMetric, bool)>,
}

#[derive(Debug, Default)]
pub(crate) struct StructureScanOutput {
    pub(crate) detections: Vec<DetectedEvidence>,
    pub(crate) raw_metrics: Option<Vec<RawStructureFileMetric>>,
}

#[derive(Debug, Clone, Copy)]
struct AstSignalNeeds {
    functions: bool,
    complexity: bool,
    nesting: bool,
    types: bool,
}

impl AstSignalNeeds {
    const fn all() -> Self {
        Self {
            functions: true,
            complexity: true,
            nesting: true,
            types: true,
        }
    }

    const fn any(self) -> bool {
        self.functions || self.types
    }
}

pub(crate) fn scan_parsed_structure_with_metrics(
    files: &[ParsedSourceFile],
    options: &StructureOptions,
    collect_raw_metrics: bool,
    wanted: impl Fn(Rule) -> bool,
) -> Result<StructureScanOutput> {
    let mut detections = Vec::new();
    let mut raw_metrics = collect_raw_metrics.then(|| Vec::with_capacity(files.len()));
    let want_redefined = wanted(Rule::RedefinedName);
    let want_fn =
        wanted(Rule::LongFunction) || wanted(Rule::ComplexFunction) || wanted(Rule::DeepNesting);
    let want_types = wanted(Rule::LargeType);
    let needs = AstSignalNeeds {
        functions: collect_raw_metrics || want_fn,
        complexity: collect_raw_metrics || wanted(Rule::ComplexFunction),
        nesting: collect_raw_metrics || wanted(Rule::DeepNesting),
        types: collect_raw_metrics || want_types,
    };

    for file in files {
        let spec = file.family.spec();
        if want_redefined
            && spec
                .capabilities
                .contains(LanguageCapability::RedefinedName)
        {
            redefined_name::scan(file, &mut detections);
        }
        let is_test = is_test_path(std::path::Path::new(&file.file.display_path));
        let want_detections =
            (!is_test || options.include_test_structure) && (want_fn || want_types);
        if (!want_detections && !collect_raw_metrics) || !needs.any() {
            continue;
        }
        let root = file.tree.root_node();
        let include_inline_tests = options.include_test_structure || collect_raw_metrics;
        let ast_signals =
            collect_ast_signals(root, &file.file.source, spec, include_inline_tests, needs);

        if want_detections {
            if want_fn {
                let prod_functions = ast_signals
                    .functions
                    .iter()
                    .filter(|(_, in_inline_test)| {
                        !*in_inline_test || options.include_test_structure
                    })
                    .map(|(metric, _)| metric);
                scan_function_metrics(
                    &file.file,
                    prod_functions,
                    options,
                    &wanted,
                    &mut detections,
                );
            }
            if want_types {
                let prod_types = ast_signals
                    .types
                    .iter()
                    .filter(|(_, in_inline_test)| {
                        !*in_inline_test || options.include_test_structure
                    })
                    .map(|(metric, _)| metric);
                scan_type_metrics(&file.file, prod_types, options, &mut detections);
            }
        }

        if let Some(metrics_out) = &mut raw_metrics {
            metrics_out.push(build_raw_structure_file_metric(file, is_test, ast_signals));
        }
    }

    Ok(StructureScanOutput {
        detections,
        raw_metrics,
    })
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
            let ast_signals =
                collect_ast_signals(root, &file.file.source, spec, true, AstSignalNeeds::all());
            build_raw_structure_file_metric(file, is_test, ast_signals)
        })
        .collect()
}

fn build_raw_structure_file_metric(
    file: &ParsedSourceFile,
    is_test: bool,
    ast_signals: CollectedAstSignals,
) -> RawStructureFileMetric {
    let root = file.tree.root_node();
    let spec = file.family.spec();
    let path = file.file.display_path.clone();
    RawStructureFileMetric {
        path: path.clone(),
        imports: spec.count_top_level_imports(root, &file.file.source),
        public_items: spec.count_public_items(root, &file.file.source, is_test),
        is_test,
        functions: ast_signals
            .functions
            .into_iter()
            .map(|(function, in_inline_test)| RawStructureFunctionMetric {
                path: path.clone(),
                name: function.name,
                line: function.line,
                loc: function.lines,
                complexity: function.complexity,
                nesting_depth: function.nesting_depth,
                parameter_count: function.parameter_count,
                is_test: is_test || in_inline_test,
            })
            .collect(),
        types: ast_signals
            .types
            .into_iter()
            .map(|(type_metric, in_inline_test)| RawStructureTypeMetric {
                path: path.clone(),
                name: type_metric.name,
                line: type_metric.line,
                loc: type_metric.lines,
                member_count: type_metric.members,
                is_test: is_test || in_inline_test,
            })
            .collect(),
    }
}

fn collect_ast_signals(
    root: Node<'_>,
    source: &str,
    spec: &'static LanguageSpec,
    include_inline_tests: bool,
    needs: AstSignalNeeds,
) -> CollectedAstSignals {
    let mut ast_signals = CollectedAstSignals::default();
    collect_ast_signals_from(
        root,
        source,
        spec,
        include_inline_tests,
        false,
        needs,
        &mut ast_signals,
    );
    ast_signals
}

fn collect_ast_signals_from(
    node: Node<'_>,
    source: &str,
    spec: &'static LanguageSpec,
    include_inline_tests: bool,
    in_inline_test: bool,
    needs: AstSignalNeeds,
    ast_signals: &mut CollectedAstSignals,
) {
    let in_inline_test = in_inline_test || spec.is_inline_test_item(node, source);
    if in_inline_test && !include_inline_tests {
        return;
    }

    if needs.functions
        && let Some(parts) = function_parts(node, source, spec)
    {
        let parameter_count = parts
            .parameters
            .map(|params| spec.extract_parameters(params, source).len())
            .unwrap_or(0);
        let body_is_self = parts.body.id() == node.id();
        ast_signals.functions.push((
            FunctionMetric {
                name: parts.name,
                line: node.start_position().row + 1,
                lines: node_line_span(node),
                parameter_count,
                complexity: if needs.complexity {
                    complexity(parts.body, body_is_self, source, spec)
                } else {
                    0
                },
                nesting_depth: if needs.nesting {
                    max_nesting_depth(parts.body, body_is_self, spec)
                } else {
                    0
                },
            },
            in_inline_test,
        ));
    }

    if needs.types
        && let Some(metric) = type_metric(node, source, spec)
    {
        ast_signals.types.push((metric, in_inline_test));
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_ast_signals_from(
            child,
            source,
            spec,
            include_inline_tests,
            in_inline_test,
            needs,
            ast_signals,
        );
    }
}

#[cfg(test)]
mod tests;
