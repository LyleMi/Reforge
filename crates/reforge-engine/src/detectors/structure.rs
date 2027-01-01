mod function_detections;
mod redefined_name;
mod syntax_metrics;

use function_detections::{scan_function_metrics, scan_type_metrics};
use syntax_metrics::{body_complexity_and_nesting, count_type_members};

use tree_sitter::Node;

use crate::execution::ThresholdSettings;
use crate::index::{ParsedSourceFile, is_test_path};
use crate::lang::{LanguageCapability, LanguageSpec, node_line_span};
use crate::model::{DetectedEvidence, FunctionRawMetric, Rule, TypeRawMetric};

pub(crate) const RULES: &[Rule] = &[
    Rule::LongFunction,
    Rule::ComplexFunction,
    Rule::DeepNesting,
    Rule::LargeType,
    Rule::RedefinedName,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawStructureFileMetric {
    pub path: String,
    pub imports: usize,
    pub public_items: usize,
    pub functions: Vec<FunctionRawMetric>,
    pub types: Vec<TypeRawMetric>,
}

#[derive(Debug, Default)]
struct CollectedAstSignals {
    functions: Vec<FunctionRawMetric>,
    types: Vec<TypeRawMetric>,
}

#[derive(Debug, Default)]
pub(crate) struct StructureScanOutput {
    pub(crate) detections: Vec<DetectedEvidence>,
    pub(crate) raw_metrics: Option<Vec<RawStructureFileMetric>>,
}

#[derive(Debug, Clone, Copy)]
struct AstSignalNeeds {
    functions: bool,
    function_parameters: bool,
    complexity: bool,
    nesting: bool,
    types: bool,
    type_members: bool,
}

impl AstSignalNeeds {
    const fn outline(include_types: bool) -> Self {
        Self {
            functions: true,
            function_parameters: false,
            complexity: false,
            nesting: false,
            types: include_types,
            type_members: false,
        }
    }

    const fn any(self) -> bool {
        self.functions || self.types
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StructureMetricsMode {
    None,
    Outline { include_types: bool },
    Full,
}

pub(crate) fn collect_file_outline(
    file: &ParsedSourceFile,
    file_is_test: bool,
    include_types: bool,
) -> (Vec<FunctionRawMetric>, Vec<TypeRawMetric>) {
    let signals = collect_ast_signals(
        file,
        file_is_test,
        true,
        false,
        AstSignalNeeds::outline(include_types),
    );
    (signals.functions, signals.types)
}

pub(crate) fn scan_parsed_structure_with_metrics(
    files: &[ParsedSourceFile],
    thresholds: &ThresholdSettings,
    metrics_mode: StructureMetricsMode,
    wanted: impl Fn(Rule) -> bool,
) -> StructureScanOutput {
    let mut detections = Vec::new();
    let collect_full = metrics_mode == StructureMetricsMode::Full;
    let collect_outline = metrics_mode != StructureMetricsMode::None;
    let outline_types = matches!(
        metrics_mode,
        StructureMetricsMode::Full
            | StructureMetricsMode::Outline {
                include_types: true
            }
    );
    let mut raw_metrics = collect_outline.then(|| Vec::with_capacity(files.len()));
    let want_redefined = wanted(Rule::RedefinedName);
    let want_fn =
        wanted(Rule::LongFunction) || wanted(Rule::ComplexFunction) || wanted(Rule::DeepNesting);
    let want_types = wanted(Rule::LargeType);
    let needs = AstSignalNeeds {
        functions: collect_outline || want_fn,
        function_parameters: collect_full,
        complexity: collect_full || wanted(Rule::ComplexFunction),
        nesting: collect_full || wanted(Rule::DeepNesting),
        types: outline_types || want_types,
        type_members: collect_full || want_types,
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
        let file_is_test = is_test_path(std::path::Path::new(&file.file.display_path));
        let want_detections = !file_is_test && (want_fn || want_types);
        if (!want_detections && !collect_outline) || !needs.any() {
            continue;
        }
        let ast_signals =
            collect_ast_signals(file, file_is_test, collect_outline, collect_full, needs);

        if want_detections {
            if want_fn {
                scan_function_metrics(
                    &file.file,
                    ast_signals
                        .functions
                        .iter()
                        .filter(|metric| !metric.is_test),
                    thresholds,
                    &wanted,
                    &mut detections,
                );
            }
            if want_types {
                scan_type_metrics(
                    &file.file,
                    ast_signals.types.iter().filter(|metric| !metric.is_test),
                    thresholds,
                    &mut detections,
                );
            }
        }

        if let Some(metrics_out) = &mut raw_metrics {
            metrics_out.push(if collect_full {
                build_raw_structure_file_metric(file, file_is_test, ast_signals)
            } else {
                RawStructureFileMetric {
                    path: file.file.display_path.clone(),
                    imports: 0,
                    public_items: 0,
                    functions: ast_signals.functions,
                    types: ast_signals.types,
                }
            });
        }
    }

    StructureScanOutput {
        detections,
        raw_metrics,
    }
}

fn build_raw_structure_file_metric(
    file: &ParsedSourceFile,
    file_is_test: bool,
    ast_signals: CollectedAstSignals,
) -> RawStructureFileMetric {
    let root = file.tree.root_node();
    let spec = file.family.spec();
    RawStructureFileMetric {
        path: file.file.display_path.clone(),
        imports: spec.count_top_level_imports(root, &file.file.source),
        public_items: spec.count_public_items(root, &file.file.source, file_is_test),
        functions: ast_signals.functions,
        types: ast_signals.types,
    }
}

fn collect_ast_signals(
    file: &ParsedSourceFile,
    file_is_test: bool,
    include_inline_tests: bool,
    full_metrics: bool,
    needs: AstSignalNeeds,
) -> CollectedAstSignals {
    let mut collector = AstSignalCollector {
        path: &file.file.display_path,
        source: &file.file.source,
        spec: file.family.spec(),
        file_is_test,
        include_inline_tests,
        full_metrics,
        needs,
        signals: CollectedAstSignals::default(),
    };
    collector.visit(file.tree.root_node(), false);
    collector.signals
}

struct AstSignalCollector<'a> {
    path: &'a str,
    source: &'a str,
    spec: &'static LanguageSpec,
    file_is_test: bool,
    include_inline_tests: bool,
    full_metrics: bool,
    needs: AstSignalNeeds,
    signals: CollectedAstSignals,
}

impl AstSignalCollector<'_> {
    fn visit(&mut self, node: Node<'_>, in_inline_test: bool) {
        let in_inline_test = in_inline_test || self.spec.is_inline_test_item(node, self.source);
        if in_inline_test && !self.include_inline_tests {
            return;
        }
        let is_test = self.file_is_test || in_inline_test;
        let compute_metrics = !is_test || self.full_metrics;

        if self.needs.functions
            && let Some(callable) = self.spec.extract_callable(node, self.source)
        {
            let parameter_count = if self.needs.function_parameters {
                callable
                    .parameters
                    .map(|params| self.spec.extract_parameters(params, self.source).len())
                    .unwrap_or(0)
            } else {
                0
            };
            let body_is_self = callable.body.id() == node.id();
            let (complexity, nesting_depth) =
                if compute_metrics && (self.needs.complexity || self.needs.nesting) {
                    body_complexity_and_nesting(
                        callable.body,
                        body_is_self,
                        self.source,
                        self.spec,
                        self.needs.complexity,
                        self.needs.nesting,
                    )
                } else {
                    (0, 0)
                };
            self.signals.functions.push(FunctionRawMetric {
                path: self.path.to_owned(),
                name: callable.name.unwrap_or_else(|| "<anonymous>".to_owned()),
                line: node.start_position().row + 1,
                loc: node_line_span(node),
                complexity,
                nesting_depth,
                parameter_count,
                is_test,
            });
        }

        if self.needs.types
            && let Some(name) = self.spec.extract_type_name(node, self.source)
        {
            self.signals.types.push(TypeRawMetric {
                path: self.path.to_owned(),
                name,
                line: node.start_position().row + 1,
                loc: node_line_span(node),
                member_count: if compute_metrics && self.needs.type_members {
                    count_type_members(node, self.spec)
                } else {
                    0
                },
                is_test,
            });
        }

        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.visit(child, in_inline_test);
        }
    }
}

#[cfg(test)]
mod tests;
