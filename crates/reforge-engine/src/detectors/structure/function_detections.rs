use tree_sitter::Node;

use crate::detectors::similarity::SourceFile;
use crate::evidence_analysis::DetectedEvidenceInput;
use crate::model::{DetectedMeasurement, MetricId, Rule};

use super::{
    FUNCTION_DENSITY_LINE_UNIT, FileSignals, FunctionMetric, StructureOptions, StructureTraversal,
    TypeMetric, collect_data_clumps, count_imports, count_public_items, node_line_span,
};

pub(super) fn scan_function_metrics(
    file: &SourceFile,
    functions: &[FunctionMetric],
    options: &StructureOptions,
    signals: &mut FileSignals,
) {
    for function in functions {
        for signal in FUNCTION_DETECTION_SIGNALS {
            push_function_threshold_detection(file, function, options, signals, signal);
        }
        collect_data_clumps(file, function, options, signals);
    }
}

const FUNCTION_DETECTION_SIGNALS: [FunctionDetectionSignal; 4] = [
    FunctionDetectionSignal::LongFunction,
    FunctionDetectionSignal::ComplexFunction,
    FunctionDetectionSignal::DeepNesting,
    FunctionDetectionSignal::ManyParameters,
];

#[derive(Debug, Clone, Copy)]
enum FunctionDetectionSignal {
    LongFunction,
    ComplexFunction,
    DeepNesting,
    ManyParameters,
}

fn push_function_threshold_detection(
    file: &SourceFile,
    function: &FunctionMetric,
    options: &StructureOptions,
    signals: &mut FileSignals,
    signal: FunctionDetectionSignal,
) {
    if !signal.exceeds(function, options) {
        return;
    }
    let value = signal.value(function);
    let threshold = signal.threshold(options);

    signals
        .detections
        .push(crate::model::DetectedEvidence::from(
            DetectedEvidenceInput::new(
                signal.kind(),
                file.display_path.clone(),
                Some(function.line),
                signal.message(function),
                vec![DetectedMeasurement::threshold(
                    signal.metric_name(),
                    value,
                    threshold,
                    signal.unit(),
                )],
            )
            .with_symbol_subject(
                "function",
                function.name.clone(),
                Some(format!("arity:{}", function.parameter_count)),
            ),
        ));
}

impl FunctionDetectionSignal {
    fn exceeds(self, function: &FunctionMetric, options: &StructureOptions) -> bool {
        self.value(function) > self.threshold(options)
    }

    fn kind(self) -> Rule {
        match self {
            Self::LongFunction => Rule::LongFunction,
            Self::ComplexFunction => Rule::ComplexFunction,
            Self::DeepNesting => Rule::DeepNesting,
            Self::ManyParameters => Rule::ManyParameters,
        }
    }

    fn metric_name(self) -> MetricId {
        match self {
            Self::LongFunction => MetricId::FunctionLoc,
            Self::ComplexFunction => MetricId::FunctionComplexity,
            Self::DeepNesting => MetricId::FunctionNestingDepth,
            Self::ManyParameters => MetricId::FunctionParameterCount,
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Self::LongFunction => "lines",
            Self::ComplexFunction => "complexity",
            Self::DeepNesting => "levels",
            Self::ManyParameters => "parameters",
        }
    }

    fn value(self, function: &FunctionMetric) -> usize {
        match self {
            Self::LongFunction => function.lines,
            Self::ComplexFunction => function.complexity,
            Self::DeepNesting => function.nesting_depth,
            Self::ManyParameters => function.parameter_count,
        }
    }

    fn threshold(self, options: &StructureOptions) -> usize {
        match self {
            Self::LongFunction => options.max_function_lines,
            Self::ComplexFunction => options.max_function_complexity,
            Self::DeepNesting => options.max_nesting_depth,
            Self::ManyParameters => options.max_function_parameters,
        }
    }

    fn message(self, function: &FunctionMetric) -> String {
        match self {
            Self::LongFunction => format!(
                "function `{}` spans {} lines; consider extracting smaller steps",
                function.name, function.lines
            ),
            Self::ComplexFunction => format!(
                "function `{}` has estimated complexity {}; consider reducing branches",
                function.name, function.complexity
            ),
            Self::DeepNesting => format!(
                "function `{}` nests control flow {} levels deep",
                function.name, function.nesting_depth
            ),
            Self::ManyParameters => format!(
                "function `{}` has {} parameters; consider grouping related data",
                function.name, function.parameter_count
            ),
        }
    }
}

pub(super) fn scan_type_metrics(
    file: &SourceFile,
    types: &[TypeMetric],
    options: &StructureOptions,
    signals: &mut FileSignals,
) {
    for type_metric in types {
        if type_metric.lines > options.max_type_lines
            || type_metric.members > options.max_type_members
        {
            signals
                .detections
                .push(crate::model::DetectedEvidence::from(DetectedEvidenceInput::new(
                Rule::LargeType,
                file.display_path.clone(),
                Some(type_metric.line),
                format!(
                    "type `{}` spans {} lines and has {} members; consider splitting responsibilities",
                    type_metric.name, type_metric.lines, type_metric.members
                ),
                vec![
                    DetectedMeasurement::threshold(
                        MetricId::TypeLoc,
                        type_metric.lines,
                        options.max_type_lines,
                        "lines",
                    ),
                    DetectedMeasurement::threshold(
                        MetricId::TypeMemberCount,
                        type_metric.members,
                        options.max_type_members,
                        "members",
                    ),
                ],
                )
                .with_symbol_subject("type", type_metric.name.clone(), None)));
        }
    }
}

pub(super) fn scan_file_metrics(
    file: &SourceFile,
    root: Node<'_>,
    traversal: StructureTraversal<'_>,
    options: &StructureOptions,
    signals: &mut FileSignals,
) {
    let imports = count_imports(root, traversal.family, traversal.source);
    if imports > options.max_imports {
        signals
            .detections
            .push(crate::model::DetectedEvidence::from(
                DetectedEvidenceInput::new(
                    Rule::ImportHeavyFile,
                    file.display_path.clone(),
                    Some(1),
                    format!("file has {imports} imports; consider reducing module coupling"),
                    vec![DetectedMeasurement::threshold(
                        MetricId::FileImports,
                        imports,
                        options.max_imports,
                        "imports",
                    )],
                )
                .with_file_subject(),
            ));
    }

    let public_items = count_public_items(root, traversal);
    if public_items > options.max_public_items {
        signals
            .detections
            .push(crate::model::DetectedEvidence::from(
                DetectedEvidenceInput::new(
                    Rule::LargePublicSurface,
                    file.display_path.clone(),
                    Some(1),
                    format!("file exposes {public_items} public/exported items"),
                    vec![DetectedMeasurement::threshold(
                        MetricId::FilePublicItems,
                        public_items,
                        options.max_public_items,
                        "items",
                    )],
                )
                .with_file_subject(),
            ));
    }
}

pub(super) fn scan_function_proliferation(
    file: &SourceFile,
    root: Node<'_>,
    functions: &[FunctionMetric],
    options: &StructureOptions,
    signals: &mut FileSignals,
) {
    let module_functions = functions
        .iter()
        .filter(|function| function.callable_depth == 0 && !function.is_anonymous)
        .collect::<Vec<_>>();
    let function_count = module_functions.len();
    if function_count <= options.max_functions_per_file {
        return;
    }

    let file_lines = node_line_span(root).max(1);
    let functions_per_100_lines = function_count
        .saturating_mul(FUNCTION_DENSITY_LINE_UNIT)
        .div_ceil(file_lines);
    if functions_per_100_lines <= options.max_functions_per_100_lines {
        return;
    }

    let small_function_count = module_functions
        .iter()
        .filter(|function| is_small_simple_function(function))
        .count();
    let small_function_ratio =
        small_function_count.saturating_mul(FUNCTION_DENSITY_LINE_UNIT) / function_count;
    if small_function_ratio <= options.max_small_function_ratio {
        return;
    }

    signals
        .detections
        .push(crate::model::DetectedEvidence::from(DetectedEvidenceInput::new(
            Rule::FunctionProliferation,
            file.display_path.clone(),
            Some(1),
            format!(
                "file defines {function_count} functions with {functions_per_100_lines} functions per 100 lines and {small_function_ratio}% small simple functions"
            ),
            vec![
                DetectedMeasurement::threshold(
                    MetricId::FileFunctionCount,
                    function_count,
                    options.max_functions_per_file,
                    "functions",
                ),
                DetectedMeasurement::threshold(
                    MetricId::FileFunctionsPerHundredLines,
                    functions_per_100_lines,
                    options.max_functions_per_100_lines,
                    "functions",
                ),
                DetectedMeasurement::threshold(
                    MetricId::FileSmallFunctionRatio,
                    small_function_ratio,
                    options.max_small_function_ratio,
                    "percent",
                ),
            ],
        ).with_file_subject()));
}

fn is_small_simple_function(function: &FunctionMetric) -> bool {
    function.lines <= 5 && function.complexity <= 1 && function.parameter_count <= 3
}
