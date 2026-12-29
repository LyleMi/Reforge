use crate::evidence_analysis::DetectedEvidenceInput;
use crate::index::SourceFile;
use crate::model::{DetectedEvidence, DetectedMeasurement, MetricId, Rule};

use super::{FunctionMetric, StructureOptions, TypeMetric};

pub(super) fn scan_function_metrics(
    file: &SourceFile,
    functions: &[FunctionMetric],
    options: &StructureOptions,
    detections: &mut Vec<DetectedEvidence>,
) {
    for function in functions {
        for signal in FUNCTION_DETECTION_SIGNALS {
            push_function_threshold_detection(file, function, options, detections, signal);
        }
    }
}

const FUNCTION_DETECTION_SIGNALS: [FunctionDetectionSignal; 3] = [
    FunctionDetectionSignal::LongFunction,
    FunctionDetectionSignal::ComplexFunction,
    FunctionDetectionSignal::DeepNesting,
];

#[derive(Debug, Clone, Copy)]
enum FunctionDetectionSignal {
    LongFunction,
    ComplexFunction,
    DeepNesting,
}

fn push_function_threshold_detection(
    file: &SourceFile,
    function: &FunctionMetric,
    options: &StructureOptions,
    detections: &mut Vec<DetectedEvidence>,
    signal: FunctionDetectionSignal,
) {
    if !signal.exceeds(function, options) {
        return;
    }
    let value = signal.value(function);
    let threshold = signal.threshold(options);

    detections.push(DetectedEvidence::from(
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
        }
    }

    fn metric_name(self) -> MetricId {
        match self {
            Self::LongFunction => MetricId::FunctionLoc,
            Self::ComplexFunction => MetricId::FunctionComplexity,
            Self::DeepNesting => MetricId::FunctionNestingDepth,
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Self::LongFunction => "lines",
            Self::ComplexFunction => "complexity",
            Self::DeepNesting => "levels",
        }
    }

    fn value(self, function: &FunctionMetric) -> usize {
        match self {
            Self::LongFunction => function.lines,
            Self::ComplexFunction => function.complexity,
            Self::DeepNesting => function.nesting_depth,
        }
    }

    fn threshold(self, options: &StructureOptions) -> usize {
        match self {
            Self::LongFunction => options.max_function_lines,
            Self::ComplexFunction => options.max_function_complexity,
            Self::DeepNesting => options.max_nesting_depth,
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
        }
    }
}

pub(super) fn scan_type_metrics(
    file: &SourceFile,
    types: &[TypeMetric],
    options: &StructureOptions,
    detections: &mut Vec<DetectedEvidence>,
) {
    for type_metric in types {
        if type_metric.lines > options.max_type_lines
            || type_metric.members > options.max_type_members
        {
            detections.push(DetectedEvidence::from(
                DetectedEvidenceInput::new(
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
                .with_symbol_subject("type", type_metric.name.clone(), None),
            ));
        }
    }
}
